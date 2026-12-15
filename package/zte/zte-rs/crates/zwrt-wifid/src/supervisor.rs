// SPDX-License-Identifier: GPL-2.0-only
//! Direct `/usr/sbin/hostapd` process supervisor for `zwrt-wifid daemon`.
//!
//! Spawns `hostapd` with ONLY the generated per-radio configs (`radio_2g` and `radio_5g`,
//! which already embed MLO `mld_ap=1`/`mld_addr`/`link_id` directives), respawns with
//! exponential backoff on unexpected exit, terminates cleanly on `SIGTERM`/`SIGINT` without
//! leaving zombies, and gracefully skips launching when the binary is absent (offline/unit tests).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use zte_sys::libc_ffi::{kill, pid_t, SIGTERM};

use crate::hostapd_cfg::GeneratedHostapdBundle;

pub const DEFAULT_HOSTAPD_BIN: &str = "/usr/sbin/hostapd";
const DEFAULT_BASE_BACKOFF_MS: u64 = 1000;
const DEFAULT_MAX_BACKOFF_MS: u64 = 15_000;
const HEALTHY_UPTIME_SECS: u64 = 30;
const STOP_GRACE_MS: u64 = 2000;

/// Extract ONLY the generated per-radio `hostapd` config paths (`radio_2g` and `radio_5g`).
///
/// Explicitly omits the standalone `mlo_group` descriptor (`hostapd-zte-mld0.conf`), which
/// lacks `hw_mode`/`channel` because MLO link parameters are embedded in the per-radio configs.
pub fn radio_config_paths(out_dir: &Path, bundle: &GeneratedHostapdBundle) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(2);
    if let Some((ref fname, _)) = bundle.radio_2g {
        paths.push(out_dir.join(fname));
    }
    if let Some((ref fname, _)) = bundle.radio_5g {
        paths.push(out_dir.join(fname));
    }
    paths
}

/// Supervises a single `/usr/sbin/hostapd` process across all active MT7993 radio configs.
pub struct HostapdSupervisor {
    bin_path: PathBuf,
    config_paths: Vec<PathBuf>,
    ctrl_dir: Option<PathBuf>,
    child: Option<Child>,
    started_at: Option<Instant>,
    next_spawn_at: Option<Instant>,
    base_backoff_ms: u64,
    max_backoff_ms: u64,
    cur_backoff_ms: u64,
    restart_count: u64,
    missing_logged: bool,
}

impl HostapdSupervisor {
    pub fn new(bin_path: PathBuf, config_paths: Vec<PathBuf>, ctrl_dir: Option<PathBuf>) -> Self {
        Self {
            bin_path,
            config_paths,
            ctrl_dir,
            child: None,
            started_at: None,
            next_spawn_at: None,
            base_backoff_ms: DEFAULT_BASE_BACKOFF_MS,
            max_backoff_ms: DEFAULT_MAX_BACKOFF_MS,
            cur_backoff_ms: DEFAULT_BASE_BACKOFF_MS,
            restart_count: 0,
            missing_logged: false,
        }
    }

    /// Override backoff window (used by unit tests for fast deterministic respawn verification).
    pub fn with_backoff_bounds(mut self, base_ms: u64, max_ms: u64) -> Self {
        self.base_backoff_ms = base_ms.max(10);
        self.max_backoff_ms = max_ms.max(self.base_backoff_ms);
        self.cur_backoff_ms = self.base_backoff_ms;
        self
    }

    pub fn is_running(&self) -> bool {
        self.child.is_some()
    }

    pub fn child_pid(&self) -> Option<u32> {
        self.child.as_ref().map(|c| c.id())
    }

    pub fn restart_count(&self) -> u64 {
        self.restart_count
    }

    pub fn config_paths(&self) -> &[PathBuf] {
        &self.config_paths
    }

    /// Spawn `hostapd` if not currently running and backoff timer has elapsed.
    /// Gracefully no-ops if `bin_path` does not exist on disk.
    pub fn spawn_if_needed(&mut self) -> bool {
        if self.child.is_some() || self.config_paths.is_empty() {
            return self.child.is_some();
        }
        if !self.bin_path.exists() {
            if !self.missing_logged {
                eprintln!(
                    "zwrt-wifid: hostapd binary '{}' not found; skipping radio process supervision",
                    self.bin_path.display()
                );
                self.missing_logged = true;
            }
            return false;
        }
        if let Some(when) = self.next_spawn_at {
            if Instant::now() < when {
                return false;
            }
        }
        if let Some(ref cdir) = self.ctrl_dir {
            let _ = fs::create_dir_all(cdir);
        }

        let mut cmd = Command::new(&self.bin_path);
        for cfg in &self.config_paths {
            cmd.arg(cfg);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());

        match cmd.spawn() {
            Ok(child) => {
                self.child = Some(child);
                self.started_at = Some(Instant::now());
                self.next_spawn_at = None;
                self.missing_logged = false;
                true
            }
            Err(e) => {
                eprintln!(
                    "zwrt-wifid: failed to spawn '{}': {e} (retrying in {} ms)",
                    self.bin_path.display(),
                    self.cur_backoff_ms
                );
                self.schedule_backoff();
                false
            }
        }
    }

    /// Poll child health, reaping unexpected exits and scheduling exponential-backoff respawns.
    pub fn poll(&mut self) -> bool {
        let exited = if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => Some(Ok(status)),
                Ok(None) => None,
                Err(e) => Some(Err(e)),
            }
        } else {
            None
        };

        if let Some(res) = exited {
            self.child = None;
            let ran_healthy = self
                .started_at
                .take()
                .map(|t| t.elapsed() >= Duration::from_secs(HEALTHY_UPTIME_SECS))
                .unwrap_or(false);
            if ran_healthy {
                self.cur_backoff_ms = self.base_backoff_ms;
            }
            self.restart_count = self.restart_count.saturating_add(1);
            match res {
                Ok(status) => {
                    eprintln!(
                        "zwrt-wifid: hostapd exited unexpectedly ({status}); respawning in {} ms (restart #{})",
                        self.cur_backoff_ms, self.restart_count
                    );
                }
                Err(e) => {
                    eprintln!(
                        "zwrt-wifid: hostapd wait failed ({e}); respawning in {} ms (restart #{})",
                        self.cur_backoff_ms, self.restart_count
                    );
                }
            }
            self.schedule_backoff();
        }

        if self.child.is_none() {
            self.spawn_if_needed()
        } else {
            true
        }
    }

    /// Cleanly terminate supervised `hostapd` (`SIGTERM`, wait up to 2s, then `SIGKILL` + reap).
    pub fn stop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        self.started_at = None;
        self.next_spawn_at = None;

        let pid = child.id() as pid_t;
        if pid > 0 {
            unsafe {
                let _ = kill(pid, SIGTERM);
            }
        }

        let deadline = Instant::now() + Duration::from_millis(STOP_GRACE_MS);
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => thread::sleep(Duration::from_millis(25)),
                Err(_) => break,
            }
        }

        let _ = child.kill();
        let _ = child.wait();
    }

    fn schedule_backoff(&mut self) {
        let delay = self.cur_backoff_ms;
        self.next_spawn_at = Some(Instant::now() + Duration::from_millis(delay));
        self.cur_backoff_ms = self
            .cur_backoff_ms
            .saturating_mul(2)
            .min(self.max_backoff_ms);
    }
}

impl Drop for HostapdSupervisor {
    fn drop(&mut self) {
        self.stop();
    }
}
