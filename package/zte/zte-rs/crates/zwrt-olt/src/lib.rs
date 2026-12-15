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
pub mod xgpon;

use std::sync::{Arc, Mutex};

use crate::bus::{LinuxSpiBus, MiniOltRawSocket, Zx279201Bus};
use crate::daemon::{format_olt_error_zh, parse_pon_family, OltEngine};
use crate::epon::EponMacHal;
use crate::fabric::probe_chip;
use crate::gpon::GponMacHal;
use crate::hal::{OltError, PonFamily, PonMacHal, Result};
use crate::omci::{decode_miniolt_rx_frame, encode_miniolt_tx_frame, OmciTransport};
use crate::policy::{LinuxFttrSysfs, MonitoringPolicy, PolicyConfig};
use crate::xgpon::XgponMacHal;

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
         \x20 --omci-iface <网口>                                    OMCI 通道网口（默认 mini-olt）\n\
         \x20 --fttr-sysfs <目录>                                    FTTR 网口 sysfs 目录\n\
         子命令:\n\
         \x20 probe                                                  探测 ZX279201 芯片标识\n\
         \x20 status                                                 输出当前 OLT 状态 JSON\n\
         \x20 onus                                                   列出在线从光猫列表 JSON\n\
         \x20 discover                                               触发一次静默发现窗口\n\
         \x20 mode [制式]                                            查询或请求切换 PON 制式\n\
         \x20 policy [transparent|surveillance] [--vlan N]           查询或设置监控隔离策略\n\
         \x20 alarms [--all]                                         查询光衰/断纤/掉电告警\n\
         \x20 isolate [on|off|status]                                控制或查询 fttr0 客户端隔离"
    );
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

    let bus: Arc<dyn Zx279201Bus> = match spi_dev {
        Some(path) => Arc::new(LinuxSpiBus::new(path, None, None)),
        None => Arc::new(LinuxSpiBus::open_default()),
    };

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

    let hal = match build_hal(bus, family) {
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
    );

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

            // Dropping LaserSafetyGuard must re-assert both GPON and 10G laser disable bits!
            assert_eq!(
                bus.peek_reg(crate::regs::gpon::GDTX_TX_CFG)
                    & crate::regs::gpon::GDTX_TX_CFG_PONDIS_SOFT,
                1
            );
            assert_eq!(
                bus.peek_reg(crate::regs::xgpon::XGDTX_TX_CFG)
                    & crate::regs::xgpon::XGDTX_TX_CFG_PONDIS,
                1
            );
        }
    }
}
