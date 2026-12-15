// SPDX-License-Identifier: GPL-2.0-only
//! One short-lived worker per sample. No callback into the OMCI state or raw mmap pointers.
use super::samplers::{scan_conntrack, Conntrack};
use super::{ShmReader, SHM_SLOW_SUB_INTERVAL, SHM_VIEWER_LEASE_MS};
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::OnceLock;
use std::thread::{Builder, JoinHandle};
use zte_sys::{libc_ffi::monotonic_ms, sysfs};

type Apps = fn(&dyn Fn() -> bool) -> String;
static APPS: OnceLock<Apps> = OnceLock::new();
pub fn register_apps(collect: Apps) {
    let _ = APPS.set(collect);
}

pub(super) fn viewer_alive(viewer: u64, now: u64) -> bool {
    viewer != 0 && viewer <= now && now - viewer <= SHM_VIEWER_LEASE_MS
}

pub(super) struct Sampler {
    path: String,
    next: u64,
    pending: Option<JoinHandle<Option<(u64, Conntrack)>>>,
    last: Option<(u64, Conntrack)>,
}

impl Sampler {
    pub(super) fn new(path: &str) -> Self {
        Self { path: path.into(), next: 0, pending: None, last: None }
    }

    pub(super) fn poll(&mut self, viewer: u64, now: u64) -> Option<Conntrack> {
        if self.pending.as_ref().is_some_and(|task| task.is_finished()) {
            // Only reap completed tasks. The worker never owns or waits on the writer.
            self.last = self.pending.take()?.join().ok().flatten();
        }
        if !viewer_alive(viewer, now) {
            self.last = None;
            return None;
        }
        if self.pending.is_none() && now >= self.next {
            self.next = now.saturating_add(SHM_SLOW_SUB_INTERVAL);
            let path = self.path.clone();
            self.pending = Builder::new().name("home-sample".into()).stack_size(256 * 1024)
                .spawn(move || sample(&path)).ok();
        }
        self.last.filter(|(ts, _)| viewer_alive(*ts, now)).map(|(_, counts)| counts)
    }
}

fn sample(path: &str) -> Option<(u64, Conntrack)> {
    let reader = ShmReader::open(path, false).ok()?;
    if reader.read_snapshot()?.pid != std::process::id() { return None; }
    let active = || viewer_alive(reader.viewer_ms(), monotonic_ms());
    if !active() { return None; }
    let limit = sysfs::read_u64("/proc/sys/net/netfilter/nf_conntrack_max")
        .unwrap_or(32768).clamp(32768, 1_048_576) as u32;
    let ts = monotonic_ms();
    let counts = File::open(sysfs::resolve_path("/proc/net/nf_conntrack")).ok()
        .and_then(|file| scan_conntrack(BufReader::new(file), limit));
    if !active() { return None; }
    let apps = APPS.get().map(|collect| collect(&active))
        .unwrap_or_else(|| r#"{"available":false,"total_apps":0,"clients":0,"apps":[]}"#.into());
    let c = counts.unwrap_or_default();
    let body = format!(
        r#"{{"schema":1,"sample_mono_ms":{},"conntrack":{{"total":{},"hw":{},"sw":{},"normal":{},"complete":{}}},"apps":{}}}"#,
        ts, c.total, c.hw, c.sw, c.total - c.hw - c.sw, counts.is_some(), apps
    );
    if body.len() > 16384 || !viewer_alive(ts, monotonic_ms()) || !active() { return None; }
    let target = Path::new(path).with_file_name("zte-home-stats.v1.json");
    let tmp = target.with_extension(format!("{}.{}.tmp", std::process::id(), ts));
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).ok()?;
    if !active() || file.write_all(body.as_bytes()).is_err() || !active()
        || fs::rename(&tmp, &target).is_err()
    {
        let _ = fs::remove_file(tmp);
        return None;
    }
    counts.map(|c| (ts, c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::samplers::parse_offload_summary;
    #[test]
    fn idle_never_launches_or_touches_files() {
        let mut worker = Sampler::new("/missing");
        for viewer in [0, 1, 16_002] {
            assert_eq!(worker.poll(viewer, 16_001), None);
            assert!(worker.pending.is_none());
        }
        assert!(viewer_alive(1, 15001));
    }
    #[test]
    fn full_table_and_exact_flags() {
        let mut rows = "[OFFLOAD]\n".repeat(32766);
        rows.push_str("[OFFLOAD] [HW_OFFLOAD]\n[NOT_OFFLOAD]\n");
        assert_eq!(scan_conntrack(rows.as_bytes(), 32768),
            Some(Conntrack { total: 32768, hw: 1, sw: 32766 }));
        assert_eq!(scan_conntrack(rows.as_bytes(), 32767), None);
        assert_eq!(scan_conntrack(&b"[OFFLOAD]"[..], 1), None);
        assert_eq!(scan_conntrack("a".repeat(4097).as_bytes(), 1), None);
        let ok = "version=1 generation=3 ready=1 zcam_used=11 zcam_capacity=12";
        assert_eq!(parse_offload_summary(ok), Some(11));
        assert_eq!(parse_offload_summary(&ok.replace("=11", "=13")), None);
        assert_eq!(parse_offload_summary(&ok.replace("ready=1", "ready=0")), None);
    }
}
