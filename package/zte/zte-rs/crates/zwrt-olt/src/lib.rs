// SPDX-License-Identifier: GPL-2.0-only
//! `zwrt-olt` — Pure Open-Source Multi-PON Mini-OLT HAL & Control Engine for ZX279201.
//!
//! Zero external crates, zero closed-source runtime dependencies, zero vendor OUI/SN
//! whitelist restrictions. Supports all 3 PON MAC families integrated in ZX279201 silicon:
//! - GPON & Symmetric GPON (ITU-T G.984.3) via [`gpon::GponMacHal`]
//! - XG-PON & XGS-PON (ITU-T G.987.3 / G.9807.1) via [`xgpon::XgponMacHal`]
//! - 1G-EPON & 10G-EPON (IEEE 802.3ah / 802.3av + CTC 3.0) via [`epon::EponMacHal`]

pub mod bus;
pub mod daemon;
pub mod epon;
pub mod fabric;
pub mod gpon;
pub mod hal;
#[cfg(any(test, feature = "sim"))]
pub mod mock_ont;
pub mod omci;
pub mod policy;
pub mod regs;
pub mod ux3326;
pub mod xgpon;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::bus::{
    LaserSafetyGuard, LinuxSpiBus, LinuxUx3326I2c, MiniOltRawSocket, Zx279201Bus,
    DEFAULT_FTTR_GEM_LIST_PATH,
};
use crate::daemon::{
    format_olt_error_zh, parse_cli_command, parse_pon_family, CliCommand, LinuxPonLedController,
    OltEngine, PonLedController,
};
use crate::epon::EponMacHal;
use crate::fabric::probe_chip;
use crate::gpon::GponMacHal;
use crate::hal::{OltError, PonFamily, PonMacHal, Result};
use crate::omci::{decode_miniolt_rx_frame, encode_miniolt_tx_frame, OmciTransport};
use crate::policy::{LinuxFttrSysfs, MonitoringPolicy, PolicyConfig};
use crate::regs::{gpon as gpon_reg, top, xgpon as xgpon_reg};
use crate::ux3326::{Ux3326Calibration, Ux3326Transceiver};
use crate::xgpon::XgponMacHal;

/// Process-wide async-signal-safe stop flag for `zwrt-olt serve` (`SIGTERM` / `SIGINT`).
static SERVE_STOP_FLAG: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
mod unix_signals {
    use std::os::raw::c_int;
    use std::sync::atomic::Ordering;

    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;

    extern "C" {
        fn signal(sig: c_int, handler: extern "C" fn(c_int)) -> usize;
    }

    extern "C" fn handle_stop_signal(_sig: c_int) {
        super::SERVE_STOP_FLAG.store(true, Ordering::SeqCst);
    }

    pub fn install_serve_stop_handlers() {
        super::SERVE_STOP_FLAG.store(false, Ordering::SeqCst);
        unsafe {
            let _ = signal(SIGINT, handle_stop_signal);
            let _ = signal(SIGTERM, handle_stop_signal);
        }
    }
}

#[cfg(not(unix))]
mod unix_signals {
    use std::sync::atomic::Ordering;

    pub fn install_serve_stop_handlers() {
        super::SERVE_STOP_FLAG.store(false, Ordering::SeqCst);
    }
}

/// 懒绑定 `mini-olt` (`0x0701`) 原始套接字的真实 Linux OMCI 传输实现。
pub struct LinuxOmciTransport {
    iface: String,
    sock: Mutex<Option<MiniOltRawSocket>>,
}

impl LinuxOmciTransport {
    pub fn new(iface: impl Into<String>) -> Self {
        Self {
            iface: iface.into(),
            sock: Mutex::new(None),
        }
    }
}

impl OmciTransport for LinuxOmciTransport {
    fn exchange(&self, family: PonFamily, onu_id: u16, tx_omci: &[u8]) -> Result<Vec<u8>> {
        let wire = encode_miniolt_tx_frame(family, onu_id, tx_omci)?;
        let mut guard = self
            .sock
            .lock()
            .map_err(|_| OltError::Io("OMCI 传输锁异常".to_string()))?;
        if guard.is_none() {
            *guard = Some(MiniOltRawSocket::bind(&self.iface)?);
        }
        let sock = guard.as_ref().expect("socket initialized");
        sock.send_wire(&wire)?;
        let mut buf = [0u8; 2048];
        for _ in 0..8 {
            let n = sock.recv_wire(&mut buf)?;
            if let Ok((rx_onu, payload)) = decode_miniolt_rx_frame(&buf[..n]) {
                if rx_onu == onu_id {
                    return Ok(payload);
                }
            }
        }
        Err(OltError::Timeout(format!(
            "等待从光猫 ONU {} 的 OMCI 响应超时",
            onu_id
        )))
    }
}

fn build_hal(bus: Arc<dyn Zx279201Bus>, family: PonFamily) -> Result<Box<dyn PonMacHal>> {
    match family {
        PonFamily::Gpon | PonFamily::GponSym => Ok(Box::new(GponMacHal::new(bus, family)?)),
        PonFamily::XgPon | PonFamily::XgsPon => Ok(Box::new(XgponMacHal::new(bus, family)?)),
        PonFamily::Epon1G | PonFamily::Epon10G => Ok(Box::new(EponMacHal::new(bus, family)?)),
    }
}

fn print_cli_help() {
    println!(
        "用法: zwrt-olt [选项] <子命令>\n\
         选项:\n\
         \x20 --mode <gpon|gpon-sym|xgpon|xgspon|epon-1g|epon-10g>  指定制式（默认 gpon）\n\
         \x20 --port <0..3>                                          指定 PON 端口（默认 0）\n\
         \x20 --spi-dev <路径>                                       SPI 设备路径（默认 /dev/peripheral）\n\
         \x20 --i2c-dev <路径>                                       光模块 I2C 设备路径（默认自动发现）\n\
         \x20 --cal-file <路径>                                      UX3326S 标定文件路径（默认自动搜索）\n\
         \x20 --omci-iface <网口>                                    OMCI 通道网口（默认 mini-olt）\n\
         \x20 --fttr-sysfs <目录>                                    FTTR 网口 sysfs 目录\n\
         子命令:\n\
         \x20 probe                                                  探测 ZX279201 芯片标识\n\
         \x20 status                                                 输出当前 OLT 状态及光模块 JSON\n\
         \x20 diag                                                   输出 UX3326S 光模块实时诊断 JSON\n\
         \x20 laser-off                                              一次性安全关光并拉低 GPIO6 复位\n\
         \x20 serve [--state-file 路径] [--policy transparent|surveillance] [--isolate on|off] [--enable-laser]\n\
         \x20                                                        按需前台运行测距与监控服务（默认不驻留）\n\
         \x20 onus                                                   列出在线从光猫列表 JSON\n\
         \x20 discover                                               触发一次静默发现窗口\n\
         \x20 mode [制式]                                            查询或请求切换 PON 制式\n\
         \x20 policy [transparent|surveillance] [--vlan N]           查询或设置监控隔离策略\n\
         \x20 alarms [--all]                                         查询光衰/断纤/掉电告警\n\
         \x20 isolate [on|off|status]                                控制或查询 fttr0 客户端隔离"
    );
}

fn run_one_shot_laser_off(
    linux_bus: &LinuxSpiBus,
    pon_port: u8,
    gem_list_path: &Path,
    explicit_spi: bool,
) -> i32 {
    let mut hard_err: Option<String> = None;

    if let Some(ctrl) = linux_bus.fttr_ctrl_path() {
        if let Err(e) = fs::write(ctrl, "tx_disable=1\n") {
            hard_err.get_or_insert_with(|| format!("写入内核关光控制节点失败: {e}"));
        }
    }

    if linux_bus.dev_path().exists() || explicit_spi {
        let gpon_cfg = regs::pon_reg(gpon_reg::GDTX_TX_CFG, pon_port);
        if let Err(e) = linux_bus.modify32(
            gpon_cfg,
            gpon_reg::GDTX_TX_CFG_TXEN,
            gpon_reg::GDTX_TX_CFG_PONDIS_SOFT,
        ) {
            hard_err.get_or_insert_with(|| format_olt_error_zh(&e));
        }

        let xg_cfg = regs::pon_reg(xgpon_reg::XGDTX_TX_CFG, pon_port);
        if let Err(e) = linux_bus.modify32(
            xg_cfg,
            xgpon_reg::XGDTX_TX_CFG_TXEN,
            xgpon_reg::XGDTX_TX_CFG_PONDIS,
        ) {
            hard_err.get_or_insert_with(|| format_olt_error_zh(&e));
        }

        if let Err(e) = linux_bus.write32(top::REG_GPIO_DIR_OUT, 0) {
            hard_err.get_or_insert_with(|| format_olt_error_zh(&e));
        }
    }

    if gem_list_path.exists() {
        let _ = fs::write(gem_list_path, "");
    }

    let led = LinuxPonLedController::default();
    if !led.is_muted() {
        let _ = led.set_brightness(false);
    }

    if let Some(err) = hard_err {
        eprintln!("{err}");
        return 1;
    }

    println!(
        "{{\"操作\":\"安全关光\",\"结果\":\"已完成\",\"下行激光已开启\":false,\"gpio6已释放\":false,\"说明\":\"已关闭下行激光器并将光模块硬件复位脚拉低\"}}"
    );
    0
}

/// 按需 CLI 主入口（0 常驻后台线程，既可供独立 `zwrt-olt` 调用也可复用为 `zte-core` 多调用子命令）。
pub fn run_cli(args: &[String]) -> i32 {
    let args = match args.first().map(String::as_str) {
        Some(first) if first == "zwrt-olt" || first.ends_with("/zwrt-olt") => &args[1..],
        _ => args,
    };
    let mut family = PonFamily::Gpon;
    let mut pon_port: u8 = 0;
    let mut spi_dev: Option<String> = None;
    let mut i2c_dev: Option<String> = None;
    let mut cal_file: Option<PathBuf> = None;
    let mut omci_iface = String::from("mini-olt");
    let mut fttr_sysfs: Option<String> = None;
    let mut sub_args: Vec<&str> = Vec::new();

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" | "help" => {
                print_cli_help();
                return 0;
            }
            "--mode" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("参数错误: --mode 缺少制式名称");
                    return 2;
                };
                match parse_pon_family(val) {
                    Ok(f) => family = f,
                    Err(e) => {
                        eprintln!("{}", format_olt_error_zh(&e));
                        return 2;
                    }
                }
                i += 2;
            }
            "--port" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("参数错误: --port 缺少端口号");
                    return 2;
                };
                match val.parse::<u8>() {
                    Ok(p) if p < 4 => pon_port = p,
                    _ => {
                        eprintln!("参数错误: 无效 PON 端口号 '{val}'（允许 0..3）");
                        return 2;
                    }
                }
                i += 2;
            }
            "--spi-dev" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("参数错误: --spi-dev 缺少设备路径");
                    return 2;
                };
                spi_dev = Some(val.clone());
                i += 2;
            }
            "--i2c-dev" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("参数错误: --i2c-dev 缺少设备路径");
                    return 2;
                };
                i2c_dev = Some(val.clone());
                i += 2;
            }
            "--cal-file" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("参数错误: --cal-file 缺少文件路径");
                    return 2;
                };
                cal_file = Some(PathBuf::from(val));
                i += 2;
            }
            "--omci-iface" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("参数错误: --omci-iface 缺少网口名称");
                    return 2;
                };
                omci_iface = val.clone();
                i += 2;
            }
            "--fttr-sysfs" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("参数错误: --fttr-sysfs 缺少目录路径");
                    return 2;
                };
                fttr_sysfs = Some(val.clone());
                i += 2;
            }
            other => {
                sub_args.push(other);
                i += 1;
            }
        }
    }

    let explicit_spi = spi_dev.is_some();
    let linux_bus = Arc::new(match spi_dev {
        Some(path) => LinuxSpiBus::new(path, None, None),
        None => LinuxSpiBus::open_default(),
    });
    let bus: Arc<dyn Zx279201Bus> = linux_bus.clone();

    if sub_args.first().copied() == Some("probe") {
        return match probe_chip(bus.as_ref()) {
            Ok(info) => {
                println!(
                    "{{\"ok\":true,\"chip_id\":\"0x{:04x}\",\"raw_chip_id\":\"0x{:08x}\",\"version_data\":\"0x{:08x}\",\"init_sta\":\"0x{:08x}\"}}",
                    info.chip_id, info.raw_chip_id, info.version_data, info.init_sta
                );
                0
            }
            Err(e) => {
                eprintln!("{}", format_olt_error_zh(&e));
                1
            }
        };
    }

    let gem_list_path = match fttr_sysfs {
        Some(ref dir) => PathBuf::from(dir).join("fttr_gem_list"),
        None => PathBuf::from(DEFAULT_FTTR_GEM_LIST_PATH),
    };

    if matches!(
        sub_args.first().copied(),
        Some("laser-off" | "laser_off" | "stop-hw")
    ) {
        return run_one_shot_laser_off(linux_bus.as_ref(), pon_port, &gem_list_path, explicit_spi);
    }

    let parsed_cmd = match parse_cli_command(&sub_args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", format_olt_error_zh(&e));
            return 2;
        }
    };

    let hal = match build_hal(bus.clone(), family) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("{}", format_olt_error_zh(&e));
            return 1;
        }
    };
    let sysfs = match fttr_sysfs {
        Some(dir) => LinuxFttrSysfs::new(dir),
        None => LinuxFttrSysfs::default(),
    };
    let policy = MonitoringPolicy::new(PolicyConfig::transparent(), Box::new(sysfs));
    let mut engine = OltEngine::new(
        pon_port,
        hal,
        Box::new(LinuxOmciTransport::new(omci_iface)),
        policy,
    )
    .with_spi_bus(bus.clone());

    let cal = match cal_file {
        Some(ref path) => Ux3326Calibration::load_file(path).ok(),
        None => Ux3326Calibration::load_default(),
    };
    let i2c_opt = match i2c_dev {
        Some(path) => Some(LinuxUx3326I2c::new(path)),
        None => LinuxUx3326I2c::discover(),
    };
    if let Some(i2c) = i2c_opt {
        engine = engine.with_ux3326(Ux3326Transceiver::new(Arc::new(i2c), cal), Some(bus.clone()));
    }

    if let CliCommand::Serve(opts) = parsed_cmd {
        unix_signals::install_serve_stop_handlers();

        if opts.enable_laser {
            if let Some(ctrl) = linux_bus.fttr_ctrl_path() {
                if fs::write(ctrl, "enable=1\n").is_ok() {
                    linux_bus.set_laser_allowed(true);
                }
            } else {
                let _ = linux_bus.refresh_laser_allowed_from_sysfs();
            }
        }

        let guard = match LaserSafetyGuard::arm(
            bus.clone(),
            pon_port,
            linux_bus.fttr_ctrl_path().map(Path::to_path_buf),
            Some(gem_list_path),
        ) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("{}", format_olt_error_zh(&e));
                return 1;
            }
        };
        engine = engine.with_safety_guard(guard);

        return match engine.run_serve_loop(&opts, &SERVE_STOP_FLAG, None) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{}", format_olt_error_zh(&e));
                1
            }
        };
    }

    match engine.execute_cli(&sub_args) {
        Ok(json) => {
            println!("{json}");
            0
        }
        Err(e) => {
            eprintln!("{}", format_olt_error_zh(&e));
            1
        }
    }
}

#[cfg(test)]
mod integration_tests {
    use std::sync::Arc;

    use crate::bus::{InMemoryBus, LaserSafetyGuard};
    use crate::epon::EponMacHal;
    use crate::gpon::GponMacHal;
    use crate::hal::{GemRoute, GrantEntry, PonFamily, PonMacHal};
    use crate::xgpon::XgponMacHal;

    /// Verifies all 6 `PonFamily` modes initialize cleanly behind the unified `Box<dyn PonMacHal>`
    /// trait boundary and obey the RAII dual-register laser safety interlock.
    #[test]
    fn unified_trait_object_across_all_six_pon_modes() {
        for family in [
            PonFamily::Gpon,
            PonFamily::GponSym,
            PonFamily::XgPon,
            PonFamily::XgsPon,
            PonFamily::Epon1G,
            PonFamily::Epon10G,
        ] {
            let bus = Arc::new(InMemoryBus::new_zx279201());
            let hal: Box<dyn PonMacHal> = match family {
                PonFamily::Gpon | PonFamily::GponSym => {
                    Box::new(GponMacHal::new(bus.clone(), family).unwrap())
                }
                PonFamily::XgPon | PonFamily::XgsPon => {
                    Box::new(XgponMacHal::new(bus.clone(), family).unwrap())
                }
                PonFamily::Epon1G | PonFamily::Epon10G => {
                    Box::new(EponMacHal::new(bus.clone(), family).unwrap())
                }
            };

            assert_eq!(hal.family(), family);
            hal.init_link(0).unwrap();

            // Safety guard keeps laser locked OFF until unlocked and forces OFF on drop
            {
                let guard = LaserSafetyGuard::arm(bus.clone(), 0, None, None).unwrap();
                assert!(hal.set_tx_enable(0, true, true).is_err());

                bus.set_laser_allowed(true);
                guard.request_laser_on(true).unwrap();
                hal.set_tx_enable(0, true, true).unwrap();

                hal.open_discovery_window(0, None).unwrap();
                let alloc = family.default_traffic_alloc_id(1, 1);
                let gem = family.default_traffic_gem_id(1, 1);
                hal.bind_alloc(0, alloc, 1, true).unwrap();
                hal.bind_gem_ds(0, gem, 1, false).unwrap();
                hal.bind_gem_route(0, gem, GemRoute::EthData).unwrap();
                hal.program_bwmap(0, &[GrantEntry::data_burst(alloc, 128, 256)])
                    .unwrap();
            }

            // Dropping LaserSafetyGuard must re-assert GPON/10G laser disable bits AND pull GPIO6 LOW!
            assert_eq!(
                bus.peek_reg(crate::regs::gpon::GDTX_TX_CFG)
                    & crate::regs::gpon::GDTX_TX_CFG_PONDIS_SOFT,
                1
            );
            assert_eq!(
                bus.peek_reg(crate::regs::gpon::GDTX_TX_CFG)
                    & crate::regs::gpon::GDTX_TX_CFG_TXEN,
                0
            );
            assert_eq!(
                bus.peek_reg(crate::regs::xgpon::XGDTX_TX_CFG)
                    & crate::regs::xgpon::XGDTX_TX_CFG_PONDIS,
                1
            );
            assert_eq!(
                bus.peek_reg(crate::regs::top::REG_GPIO_DIR_OUT)
                    & crate::regs::top::GPIO6_UX3326_RST_N_BIT,
                0
            );
        }
    }
}
