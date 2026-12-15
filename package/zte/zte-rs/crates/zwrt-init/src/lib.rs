// SPDX-License-Identifier: GPL-2.0-only
//! `zwrt-init`: Production-grade pure-Rust PID 1 (`/sbin/zwrt-init` / `/sbin/init`)
//! for ZWRT-OS 2.0 replacing OpenWrt `procd` and `/etc/init.d/*` shell scripts.

pub mod phases;
pub mod supervisor;
pub mod syscall;
pub mod timing;
pub mod watchdog;

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

use phases::{
    render_boot_plan, run_phase1, run_phase2, run_phase3_emergency_lan, run_phase3_init_hooks,
    BootReport,
};
use supervisor::{
    build_dropbear_args, default_service_specs, resolve_service_order, ServiceTier, Supervisor,
};
use syscall::{sys_prctl_set_name, sys_prctl_subreaper, LiveSysOps, SignalBus, SimSysOps, SysOps};
use timing::BootTimeline;

pub const BOOT_TIMING_PATH: &str = "/run/zwrt/boot-timing.json";
pub const SUPERVISOR_STATE_PATH: &str = "/run/zwrt/supervisor-state.json";

#[derive(Debug, Default)]
struct CliOptions {
    sim_root: Option<PathBuf>,
    dry_run: bool,
    check_plan: bool,
    status: bool,
    json: bool,
    simulate_ubifs_fail: bool,
    force_non_pid1: bool,
    help: bool,
    version: bool,
}

fn is_applet_argv0(arg: &str) -> bool {
    let base = arg.rsplit('/').next().unwrap_or(arg);
    matches!(base, "zwrt-init" | "init" | "zwrt-core" | "zte-core")
}

fn parse_args(args: &[String]) -> Result<CliOptions, String> {
    let slice = match args.first() {
        Some(first) if is_applet_argv0(first) => &args[1..],
        _ => args,
    };

    let mut opts = CliOptions::default();
    let mut i = 0usize;
    while i < slice.len() {
        match slice[i].as_str() {
            "-h" | "--help" => opts.help = true,
            "-V" | "--version" => opts.version = true,
            "--dry-run" => opts.dry_run = true,
            "--check-plan" => opts.check_plan = true,
            "--status" | "status" => opts.status = true,
            "--json" | "-j" => opts.json = true,
            "--simulate-ubifs-fail" => opts.simulate_ubifs_fail = true,
            "--force-non-pid1" => opts.force_non_pid1 = true,
            "--sim-root" => {
                i += 1;
                let Some(dir) = slice.get(i) else {
                    return Err("--sim-root requires a directory argument".to_string());
                };
                opts.sim_root = Some(PathBuf::from(dir));
            }
            "boot" => {}
            other => return Err(format!("unknown option: {other}")),
        }
        i += 1;
    }
    Ok(opts)
}

fn print_usage() {
    let _ = io::stdout().write_all(
        b"zwrt-init (ZWRT-OS 2.0 PID 1 & Service Supervisor)\n\
Usage:\n\
  zwrt-init                                     Run live PID 1 boot + supervision\n\
  zwrt-init --sim-root <dir> --dry-run [--json] Execute full boot phases in sandbox\n\
  zwrt-init --check-plan [--json]               Validate mount, kmod DAG & service graph\n\
  zwrt-init status [--sim-root <dir>]           Print /run/zwrt/boot-timing.json\n\
Options:\n\
  --simulate-ubifs-fail                         Test automatic tmpfs rescue overlay fallback\n\
  --force-non-pid1                              Allow live mode when PID != 1\n\
  --json                                        Machine-readable JSON output\n",
    );
}

/// Execute all 3 boot phases and persist `/run/zwrt/boot-timing.json` + supervisor state.
pub fn execute_boot_sequence(
    ops: &dyn SysOps,
    timeline: &BootTimeline,
    supervisor: &mut Supervisor,
) -> io::Result<(BootReport, Option<watchdog::WatchdogController>)> {
    let (wdt, hostname, zram_algo, zram_disksize) = run_phase1(ops, timeline);
    let (overlay_mode, modules_loaded, modules_missing) = run_phase2(ops, timeline);
    let emergency_lan_ip = run_phase3_emergency_lan(ops, timeline);

    // Configure Dropbear (-B for blank root password / rescue mode, fallback host key path if RO)
    let dropbear_args = build_dropbear_args(ops, &overlay_mode);
    supervisor.set_service_args("dropbear", dropbear_args);

    // 1. Emergency SSH + serial console first
    supervisor.start_tier(ServiceTier::Emergency, timeline);
    // 2. One-shot cgroup v2 fortress, initial network apply, and nftables firewall apply
    run_phase3_init_hooks(ops, timeline);
    // 3. Core OS daemons
    supervisor.start_tier(ServiceTier::CoreDaemon, timeline);

    let timing_path = ops.resolve(BOOT_TIMING_PATH);
    timeline.write_atomic(&timing_path)?;

    let sup_path = ops.resolve(SUPERVISOR_STATE_PATH);
    supervisor.write_state_json(&sup_path)?;

    Ok((
        BootReport {
            overlay_mode,
            hostname,
            zram_algo,
            zram_disksize,
            modules_loaded,
            modules_missing,
            emergency_lan_ip,
            timing_path,
        },
        wdt,
    ))
}

/// Public CLI entrypoint for multi-call `zte-core` / `/sbin/zwrt-init` / `/sbin/init`.
pub fn run_cli(args: &[String]) -> i32 {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("zwrt-init: {e}");
            return 2;
        }
    };

    if opts.help {
        print_usage();
        return 0;
    }
    if opts.version {
        println!("zwrt-init 2.0.0 (ZWRT-OS 2.0 PID 1)");
        return 0;
    }

    if opts.check_plan {
        let specs = default_service_specs();
        let order = match resolve_service_order(&specs) {
            Ok(o) => o,
            Err(e) => {
                eprintln!("zwrt-init: invalid service graph: {e}");
                return 1;
            }
        };
        let names: Vec<&str> = order.iter().map(|&i| specs[i].name.as_str()).collect();
        match render_boot_plan(&names, opts.json) {
            Ok(text) => {
                println!("{text}");
                return 0;
            }
            Err(e) => {
                eprintln!("zwrt-init: invalid boot plan: {e}");
                return 1;
            }
        }
    }

    if opts.status {
        let root = opts.sim_root.unwrap_or_else(|| PathBuf::from("/"));
        let timing_path = if root == PathBuf::from("/") {
            PathBuf::from(BOOT_TIMING_PATH)
        } else {
            root.join(BOOT_TIMING_PATH.trim_start_matches('/'))
        };
        match fs::read_to_string(&timing_path) {
            Ok(data) => {
                println!("{data}");
                return 0;
            }
            Err(e) => {
                eprintln!("zwrt-init: cannot read {}: {e}", timing_path.display());
                return 1;
            }
        }
    }

    // Dry-run / simulated root mode for ARM64 test harness
    if opts.dry_run || opts.sim_root.is_some() {
        let root = opts
            .sim_root
            .unwrap_or_else(|| std::env::temp_dir().join("zwrt-init-sim"));
        if let Err(e) = fs::create_dir_all(&root) {
            eprintln!("zwrt-init: cannot create sim root {}: {e}", root.display());
            return 1;
        }
        let ops = SimSysOps::new(root, opts.simulate_ubifs_fail);
        let timeline = BootTimeline::new("dry-run");
        let mut sup = match Supervisor::from_specs(default_service_specs(), true) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("zwrt-init: {e}");
                return 1;
            }
        };

        match execute_boot_sequence(&ops, &timeline, &mut sup) {
            Ok((report, mut wdt)) => {
                if let Some(ctrl) = wdt.as_mut() {
                    ctrl.stop();
                }
                if opts.json {
                    println!("{}", timeline.to_json());
                } else {
                    println!(
                        "zwrt-init dry-run complete: hostname={} overlay={} zram={}/{}MiB kmods={}/{} lan={} timing={}",
                        report.hostname,
                        report.overlay_mode.as_str(),
                        report.zram_algo,
                        report.zram_disksize >> 20,
                        report.modules_loaded,
                        report.modules_loaded + report.modules_missing,
                        report.emergency_lan_ip,
                        report.timing_path.display(),
                    );
                }
                return 0;
            }
            Err(e) => {
                eprintln!("zwrt-init: dry-run boot failed: {e}");
                return 1;
            }
        }
    }

    // Live PID 1 mode
    let pid = unsafe { zte_sys::libc_ffi::getpid() };
    if pid != 1 && !opts.force_non_pid1 {
        eprintln!(
            "zwrt-init: refusing to run live PID 1 boot as pid={pid} (use --sim-root <dir> --dry-run, --check-plan, or --force-non-pid1)"
        );
        return 1;
    }

    let _ = sys_prctl_set_name("zwrt-init");
    if pid != 1 {
        let _ = sys_prctl_subreaper(true);
    }

    let bus = match SignalBus::install() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("zwrt-init: failed to install signal bus: {e}");
            return 1;
        }
    };

    let ops = LiveSysOps::new();
    let timeline = BootTimeline::new("live");
    let mut sup = match Supervisor::from_specs(default_service_specs(), false) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("zwrt-init: invalid service graph: {e}");
            return 1;
        }
    };

    let (_, mut wdt) = match execute_boot_sequence(&ops, &timeline, &mut sup) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("zwrt-init: boot phase warning: {e}");
            (
                BootReport {
                    overlay_mode: phases::OverlayMode::TmpfsRescue,
                    hostname: "ZWRT-G100S".to_string(),
                    zram_algo: "none".to_string(),
                    zram_disksize: 0,
                    modules_loaded: 0,
                    modules_missing: 0,
                    emergency_lan_ip: "192.168.1.1/24".to_string(),
                    timing_path: PathBuf::from(BOOT_TIMING_PATH),
                },
                None,
            )
        }
    };

    let sup_path = ops.resolve(SUPERVISOR_STATE_PATH);
    sup.run_forever(&ops, &bus, &mut wdt, &sup_path);
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    use phases::{
        load_module_with_deps, parse_elf_modinfo_depends, resolve_module_stages, select_zram_algo,
        write_linux_swap_v1_header, OverlayMode, PHASE1_EARLY_MODULES, PHASE2_MODULES,
        PIVOT_MOVE_MOUNTS,
    };
    use supervisor::{build_dropbear_args, compute_backoff_ms, ServiceSpec, ServiceState, ServiceTier};
    use zte_sys::libc_ffi::monotonic_ms;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "zwrt-init-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn module_dag_resolves_all_required_kmods_without_cycles() {
        let early = resolve_module_stages(PHASE1_EARLY_MODULES).expect("valid early DAG");
        assert!(early.iter().flatten().any(|m| m.name == "zram"));
        assert!(early.iter().flatten().any(|m| m.name == "zsmalloc"));

        let stages = resolve_module_stages(PHASE2_MODULES).expect("valid DAG");
        assert!(stages.len() >= 5);
        // Stage 0 has root modules with zero deps (incl. zx279133-ge Ethernet driver & zx279133-np!)
        let s0: Vec<&str> = stages[0].iter().map(|m| m.name).collect();
        assert!(s0.contains(&"zx279133-np"));
        assert!(s0.contains(&"zx279133-ge"));
        assert!(s0.contains(&"nf_tables"));
        assert!(s0.contains(&"tun"));
        // Verify fnoffload & npu-pon aliases exist
        let fnoff = PHASE2_MODULES
            .iter()
            .find(|m| m.name == "zx279133-fnoffload")
            .unwrap();
        assert!(fnoff.aliases.contains(&"fnoffload"));
        let pon = PHASE2_MODULES
            .iter()
            .find(|m| m.name == "zx279133-pon")
            .unwrap();
        assert!(pon.aliases.contains(&"npu-pon"));
        // mt7996e must come after zx279133-np, zx279133-fnoffload, and mt76-connac-lib
        let mt_stage = stages
            .iter()
            .position(|st| st.iter().any(|m| m.name == "mt7996e"))
            .expect("mt7996e present");
        let fn_stage = stages
            .iter()
            .position(|st| st.iter().any(|m| m.name == "zx279133-fnoffload"))
            .expect("fnoffload present");
        let connac_stage = stages
            .iter()
            .position(|st| st.iter().any(|m| m.name == "mt76-connac-lib"))
            .expect("mt76-connac-lib present");
        assert!(mt_stage > fn_stage);
        assert!(mt_stage > connac_stage);
        let total: usize = stages.iter().map(|s| s.len()).sum();
        assert_eq!(total, PHASE2_MODULES.len());
    }

    #[test]
    fn service_graph_places_emergency_before_core_daemons() {
        let specs = default_service_specs();
        let order = resolve_service_order(&specs).expect("valid service graph");
        let names: Vec<&str> = order.iter().map(|&i| specs[i].name.as_str()).collect();
        let dropbear_pos = names.iter().position(|&n| n == "dropbear").unwrap();
        let console_pos = names.iter().position(|&n| n == "serial-console").unwrap();
        let agentd_pos = names.iter().position(|&n| n == "zte-agentd").unwrap();
        let netd_pos = names.iter().position(|&n| n == "zwrt-netd").unwrap();
        let dns_pos = names.iter().position(|&n| n == "zwrt-dnsdhcp").unwrap();
        let wifi_pos = names.iter().position(|&n| n == "zwrt-wifid").unwrap();
        assert!(dropbear_pos < agentd_pos);
        assert!(dropbear_pos < netd_pos);
        assert!(console_pos < agentd_pos);
        assert!(netd_pos < dns_pos);
        assert!(netd_pos < wifi_pos);
    }

    #[test]
    fn sim_root_dry_run_records_ubifs_boot_and_timing_json() {
        let dir = temp_test_dir("ubifs");
        // Seed simulated /etc/zwrt/config.toml & /proc/meminfo & /sys/block/zram0/comp_algorithm
        fs::create_dir_all(dir.join("etc/zwrt")).unwrap();
        fs::write(
            dir.join("etc/zwrt/config.toml"),
            "[system]\nhostname = \"G100S-LAB\"\n",
        )
        .unwrap();
        fs::create_dir_all(dir.join("proc")).unwrap();
        fs::write(dir.join("proc/meminfo"), "MemTotal:         524288 kB\n").unwrap();
        fs::create_dir_all(dir.join("sys/block/zram0")).unwrap();
        fs::write(
            dir.join("sys/block/zram0/comp_algorithm"),
            "lzo-rle [lz4] zstd\n",
        )
        .unwrap();

        let ops = SimSysOps::new(dir.clone(), false);
        let timeline = BootTimeline::new("dry-run");
        let mut sup = Supervisor::from_specs(default_service_specs(), true).unwrap();
        let (report, mut wdt) = execute_boot_sequence(&ops, &timeline, &mut sup).unwrap();
        if let Some(ctrl) = wdt.as_mut() {
            ctrl.stop();
        }

        assert_eq!(report.overlay_mode, OverlayMode::Ubifs);
        assert_eq!(report.hostname, "G100S-LAB");
        assert_eq!(report.zram_algo, "zstd");
        assert_eq!(report.zram_disksize, 256 * 1024 * 1024);
        assert_eq!(report.modules_loaded, PHASE2_MODULES.len());
        assert_eq!(report.emergency_lan_ip, "192.168.1.1/24");

        let json_text = fs::read_to_string(&report.timing_path).unwrap();
        assert!(json_text.contains("\"schema\":\"zwrt-boot-timing/v1\""));
        assert!(json_text.contains("\"overlay_mode\":\"ubifs\""));
        assert!(json_text.contains("\"mount:/dev\""));
        assert!(json_text.contains("\"mount:/sys/fs/cgroup\""));
        assert!(json_text.contains("\"net:br-lan\""));

        let events = ops.events();
        assert!(events.iter().any(|e| e.op == "net_set_ipv4" && e.detail.contains("192.168.1.1")));
        assert!(events.iter().any(|e| e.op == "sysctl" && e.detail == "kernel.panic=10"));
        assert!(events.iter().any(|e| e.op == "sysctl" && e.detail == "vm.swappiness=100"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ubifs_failure_triggers_automatic_tmpfs_rescue_overlay() {
        let dir = temp_test_dir("rescue");
        let ops = SimSysOps::new(dir.clone(), true);
        let timeline = BootTimeline::new("dry-run");
        let mut sup = Supervisor::from_specs(default_service_specs(), true).unwrap();
        let (report, mut wdt) = execute_boot_sequence(&ops, &timeline, &mut sup).unwrap();
        if let Some(ctrl) = wdt.as_mut() {
            ctrl.stop();
        }

        assert_eq!(report.overlay_mode, OverlayMode::TmpfsRescue);
        assert!(dir.join("overlay/.rescue_mode").exists());
        let json_text = fs::read_to_string(&report.timing_path).unwrap();
        assert!(json_text.contains("\"overlay_mode\":\"tmpfs-rescue\""));
        assert!(json_text.contains("\"status\":\"fallback\""));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn exponential_backoff_and_real_child_reap_restart_work() {
        assert_eq!(compute_backoff_ms(500, 30_000, 0), 0);
        assert_eq!(compute_backoff_ms(500, 30_000, 1), 500);
        assert_eq!(compute_backoff_ms(500, 30_000, 2), 1_000);
        assert_eq!(compute_backoff_ms(500, 30_000, 3), 2_000);
        assert_eq!(compute_backoff_ms(500, 30_000, 10), 30_000);

        // Spawn a real short-lived process (/bin/sh -c "exit 42"), reap it, verify backoff & restart
        let mut spec = ServiceSpec::new(
            "flaky-test",
            ServiceTier::CoreDaemon,
            "/bin/sh",
            &["-c", "exit 42"],
            &[],
        );
        spec.base_backoff_ms = 20;
        spec.max_backoff_ms = 200;
        spec.healthy_uptime_ms = 60_000;

        let mut sup = Supervisor::from_specs(vec![spec], false).unwrap();
        let now = monotonic_ms();
        let pid1 = sup.spawn_index(0, now).expect("spawn /bin/sh");
        assert!(pid1 > 0);
        assert_eq!(sup.services[0].state, ServiceState::Running);

        // Wait for child to exit and reap via waitpid(-1, WNOHANG)
        let deadline = monotonic_ms() + 2_000;
        let mut reaped = 0;
        while monotonic_ms() < deadline && reaped == 0 {
            reaped = sup.reap_once(monotonic_ms());
            if reaped == 0 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        assert!(reaped >= 1, "child must be reaped");
        assert_eq!(sup.services[0].state, ServiceState::Backoff);
        assert_eq!(sup.services[0].last_exit_code, Some(42));
        assert_eq!(sup.services[0].consecutive_failures, 1);

        // After backoff expires, tick_restarts spawns a new PID
        std::thread::sleep(std::time::Duration::from_millis(30));
        let restarted = sup.tick_restarts(monotonic_ms());
        assert_eq!(restarted, 1);
        assert_eq!(sup.services[0].restarts, 1);
        assert!(sup.services[0].pid.is_some());

        sup.stop_all(500);
        assert_eq!(sup.services[0].state, ServiceState::Stopped);
    }

    #[test]
    fn zram_algo_selection_and_swap_v1_header_format() {
        assert_eq!(select_zram_algo("lzo [lz4] zstd"), "zstd");
        assert_eq!(select_zram_algo("lzo [lz4]"), "lz4");
        assert_eq!(select_zram_algo("[lzo-rle]"), "lzo-rle");

        let dir = temp_test_dir("swap");
        let fake_zram = dir.join("zram0");
        fs::write(&fake_zram, vec![0u8; 64 * 1024]).unwrap();
        write_linux_swap_v1_header(&fake_zram, 64 * 1024).unwrap();
        let raw = fs::read(&fake_zram).unwrap();
        assert_eq!(&raw[4086..4096], b"SWAPSPACE2");
        assert_eq!(u32::from_ne_bytes(raw[1024..1028].try_into().unwrap()), 1);
        assert_eq!(u32::from_ne_bytes(raw[1028..1032].try_into().unwrap()), 15);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_check_plan_and_sim_root_dry_run_succeed() {
        let rc_plan = run_cli(&[
            "zwrt-init".to_string(),
            "--check-plan".to_string(),
            "--json".to_string(),
        ]);
        assert_eq!(rc_plan, 0);

        let dir = temp_test_dir("cli");
        let rc_sim = run_cli(&[
            "zwrt-init".to_string(),
            "--sim-root".to_string(),
            dir.to_string_lossy().into_owned(),
            "--dry-run".to_string(),
            "--simulate-ubifs-fail".to_string(),
        ]);
        assert_eq!(rc_sim, 0);
        assert!(dir.join("run/zwrt/boot-timing.json").exists());
        let rc_status = run_cli(&[
            "zwrt-init".to_string(),
            "status".to_string(),
            "--sim-root".to_string(),
            dir.to_string_lossy().into_owned(),
        ]);
        assert_eq!(rc_status, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cycle_detection_and_orphan_reap_and_shutdown_poweroff_work() {
        // Cycle detection in module DAG
        let cyclic_mods = [
            phases::ModuleSpec {
                name: "a",
                aliases: &[],
                deps: &["b"],
                params: "",
            },
            phases::ModuleSpec {
                name: "b",
                aliases: &[],
                deps: &["a"],
                params: "",
            },
        ];
        assert!(resolve_module_stages(&cyclic_mods).is_err());

        // Cycle detection in service DAG
        let cyclic_svcs = vec![
            ServiceSpec::new("s1", ServiceTier::CoreDaemon, "/bin/true", &[], &["s2"]),
            ServiceSpec::new("s2", ServiceTier::CoreDaemon, "/bin/true", &[], &["s1"]),
        ];
        assert!(resolve_service_order(&cyclic_svcs).is_err());

        // Orphan PID reaping increments orphans_reaped cleanly
        let mut sup = Supervisor::from_specs(default_service_specs(), true).unwrap();
        sup.handle_reaped_pid(99999, 0, monotonic_ms());
        assert_eq!(sup.orphans_reaped, 1);

        // Clean shutdown path invokes umount(/overlay) and reboot(LINUX_REBOOT_CMD_POWER_OFF)
        let dir = temp_test_dir("poweroff");
        let ops = SimSysOps::new(dir.clone(), false);
        let bus = SignalBus::install().expect("install signal bus");
        SignalBus::request_shutdown(syscall::ShutdownAction::PowerOff);
        let mut wdt = watchdog::WatchdogController::start(30, true).ok();
        let sup_path = ops.resolve(SUPERVISOR_STATE_PATH);
        let act = sup.run_forever(&ops, &bus, &mut wdt, &sup_path);
        assert_eq!(act, syscall::ShutdownAction::PowerOff);
        let events = ops.events();
        assert!(events.iter().any(|e| e.op == "umount" && e.detail.contains("/overlay")));
        assert!(events
            .iter()
            .any(|e| e.op == "reboot" && e.detail.contains("4321fedc")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pivot_root_uses_mnt_moves_phase1_mounts_and_runs_init_hooks() {
        let dir = temp_test_dir("pivot-hooks");
        fs::create_dir_all(dir.join("etc")).unwrap();
        fs::write(dir.join("etc/shadow"), "root::0:0:99999:7:::\n").unwrap();

        let ops = SimSysOps::new(dir.clone(), false);
        let timeline = BootTimeline::new("dry-run");
        let mut sup = Supervisor::from_specs(default_service_specs(), true).unwrap();
        let (_, mut wdt) = execute_boot_sequence(&ops, &timeline, &mut sup).unwrap();
        if let Some(ctrl) = wdt.as_mut() {
            ctrl.stop();
        }

        let events = ops.events();
        // Overlay mounted directly on /mnt (never /mnt/newroot) and pivoted to /mnt/rom
        assert!(events
            .iter()
            .any(|e| e.op == "mount" && e.detail.contains("overlay overlayfs:/overlay -> /mnt ")));
        assert!(!events
            .iter()
            .any(|e| e.op == "mount" && e.detail.contains("/mnt/newroot")));
        assert!(events
            .iter()
            .any(|e| e.op == "pivot_root" && e.detail == "/mnt -> /mnt/rom"));

        // Every Phase 1 mount + /overlay is MS_MOVE'd from /rom/<d> -> /<d>
        for &d in PIVOT_MOVE_MOUNTS {
            let expected = format!("/rom/{d} -> /{d} (flags=0x2000");
            assert!(
                events.iter().any(|e| e.op == "mount" && e.detail.contains(&expected)),
                "missing MS_MOVE for {d}: {events:?}"
            );
        }

        // One-shot init hooks executed in exact order: sandbox -> netd -> fw
        let oneshots: Vec<&str> = events
            .iter()
            .filter(|e| e.op == "oneshot")
            .map(|e| e.detail.as_str())
            .collect();
        assert_eq!(
            oneshots,
            vec![
                "/sbin/zwrt-core zwrt-sandbox init-fortress",
                "/sbin/zwrt-core zwrt-netd apply",
                "/sbin/zwrt-core zwrt-fw apply",
            ]
        );

        // Verify timeline order: emergency dropbear -> init hooks -> core daemons
        let steps = timeline.steps();
        let dropbear_i = steps
            .iter()
            .position(|s| s.name == "svc:emergency:dropbear")
            .unwrap();
        let sandbox_i = steps
            .iter()
            .position(|s| s.name == "init:sandbox-fortress")
            .unwrap();
        let fw_i = steps.iter().position(|s| s.name == "init:fw-apply").unwrap();
        let agentd_i = steps
            .iter()
            .position(|s| s.name == "svc:daemon:zte-agentd")
            .unwrap();
        assert!(dropbear_i < sandbox_i);
        assert!(sandbox_i < fw_i);
        assert!(fw_i < agentd_i);

        // Blank root password in /etc/shadow must enable Dropbear -B
        let db = sup
            .services
            .iter()
            .find(|s| s.spec.name == "dropbear")
            .unwrap();
        assert!(db.spec.args.iter().any(|a| a == "-B"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropbear_args_respect_shadow_password_rescue_mode_and_ro_dir() {
        let dir = temp_test_dir("dropbear");
        fs::create_dir_all(dir.join("etc")).unwrap();

        // 1. Blank root password -> -B enabled
        fs::write(dir.join("etc/shadow"), "root::0:0:99999:7:::\n").unwrap();
        let ops = SimSysOps::new(dir.clone(), false);
        let args_blank = build_dropbear_args(&ops, &OverlayMode::Ubifs);
        assert!(args_blank.iter().any(|a| a == "-B"));
        assert!(!args_blank.iter().any(|a| a == "-r"));

        // 2. Hashed root password + normal UBIFS -> NO -B
        fs::write(dir.join("etc/shadow"), "root:$6$salt$hash:0:0:99999:7:::\n").unwrap();
        let args_pw = build_dropbear_args(&ops, &OverlayMode::Ubifs);
        assert!(!args_pw.iter().any(|a| a == "-B"));

        // 3. Rescue mode + RO /etc/dropbear -> -B AND /tmp/dropbear host key fallback
        let mut ops_ro = SimSysOps::new(dir.clone(), true);
        ops_ro.readonly_etc_dropbear = true;
        let args_rescue = build_dropbear_args(&ops_ro, &OverlayMode::TmpfsRescue);
        assert!(args_rescue.iter().any(|a| a == "-B"));
        assert!(args_rescue.iter().any(|a| a == "-r"));
        assert!(args_rescue
            .iter()
            .any(|a| a == "/tmp/dropbear/dropbear_ed25519_host_key"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recursive_modinfo_depends_loader_loads_prerequisites_before_leaf() {
        let dir = temp_test_dir("modinfo");
        let kdir = dir.join("lib/modules/7.3.8");
        fs::create_dir_all(&kdir).unwrap();
        fs::write(kdir.join("base_mod.ko"), b"\0name=base_mod\0depends=\0").unwrap();
        fs::write(kdir.join("mid_mod.ko"), b"\0name=mid_mod\0depends=base_mod\0").unwrap();
        fs::write(
            kdir.join("leaf_mod.ko"),
            b"\0name=leaf_mod\0depends=mid_mod,base_mod\0",
        )
        .unwrap();

        let ops = SimSysOps::new(dir.clone(), false);
        let loaded = std::sync::Mutex::new(std::collections::HashSet::new());
        let mut visiting = std::collections::HashSet::new();
        load_module_with_deps(&ops, "leaf_mod", &[], "opt=1", &loaded, &mut visiting).unwrap();

        let mods: Vec<String> = ops
            .events()
            .into_iter()
            .filter(|e| e.op == "finit_module")
            .map(|e| e.detail)
            .collect();
        assert_eq!(mods.len(), 3);
        assert!(mods[0].starts_with("base_mod "));
        assert!(mods[1].starts_with("mid_mod "));
        assert!(mods[2].starts_with("leaf_mod ") && mods[2].contains("params='opt=1'"));

        // Verify real ELF64 .modinfo parsing if 7.3.8 target modules exist in Lima VM
        let real_mt = std::path::Path::new(
            "/home/heroicus.guest/build/iStoreOS-G100S-17N3/build_dir/target-aarch64_cortex-a53_musl/root-zte/lib/modules/7.3.8/mt7996e.ko",
        );
        if real_mt.is_file() {
            let bytes = fs::read(real_mt).unwrap();
            let deps = parse_elf_modinfo_depends(&bytes);
            assert!(deps.iter().any(|d| d == "npu"));
            assert!(deps.iter().any(|d| d == "mt76-connac-lib"));
            assert!(deps.iter().any(|d| d == "mac80211"));
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
