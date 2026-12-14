// SPDX-License-Identifier: GPL-2.0-only
//! Unified ZTE ZX279133/ZX279132 Rust multi-call binary (`/usr/sbin/zte-core`).

mod dispatch;

use dispatch::{Action, Applet, ENGINE_BANNER};
use std::io::{self, Write};
use zte_sys as _;

/// Complete 21-applet multi-call dispatch table for ZTE ZX279133/ZX279132.
static APPLETS: &[Applet] = &[
    // zte-npu-ctl (4 applets)
    Applet {
        name: "npu-qos",
        entry: zte_npu_ctl::main_npu_qos,
    },
    Applet {
        name: "client-limits",
        entry: zte_npu_ctl::main_client_limits,
    },
    Applet {
        name: "zx279133-wan-ports",
        entry: zte_npu_ctl::main_wan_ports,
    },
    Applet {
        name: "cpupin",
        entry: zte_npu_ctl::main_cpupin,
    },
    // zte-sqm-ctl (1 applet)
    Applet {
        name: "sqm-npu-ctl",
        entry: zte_sqm_ctl::main_sqm_npu_ctl,
    },
    // zte-sqm-engine (2 applets)
    Applet {
        name: "sqm-npu-autorate",
        entry: zte_sqm_engine::main_sqm_npu_autorate,
    },
    Applet {
        name: "zte-pon-calibrate",
        entry: zte_sqm_engine::main_pon_calibrate,
    },
    // zte-pon-omci (4 applets)
    Applet {
        name: "zte-pond",
        entry: zte_pon_omci::main_zte_pond,
    },
    Applet {
        name: "zte-pondctl",
        entry: zte_pon_omci::main_zte_pond,
    },
    Applet {
        name: "pondctl",
        entry: zte_pon_omci::main_zte_pond,
    },
    Applet {
        name: "zte-ponctl",
        entry: zte_pon_omci::main_zte_ponctl,
    },
    // zte-pon-mgr (1 applet)
    Applet {
        name: "zte-pon-mgr",
        entry: zte_pon_mgr::main_zte_pon_mgr,
    },
    // zte-sqm-helpers (3 applets)
    Applet {
        name: "zte-npu-status",
        entry: zte_sqm_helpers::main_zte_npu_status,
    },
    Applet {
        name: "zte-mru",
        entry: zte_sqm_helpers::main_zte_mru,
    },
    Applet {
        name: "zte-wifi7",
        entry: zte_sqm_helpers::main_zte_wifi7,
    },
    // zte-hw-utils (3 applets)
    Applet {
        name: "zte-fwslot",
        entry: zte_hw_utils::main_zte_fwslot,
    },
    Applet {
        name: "zte-wlan-caldata",
        entry: zte_hw_utils::main_zte_wlan_caldata,
    },
    Applet {
        name: "zx-sec-ctl",
        entry: zte_hw_utils::main_zx_sec_ctl,
    },
    // zte-iptv (3 applets)
    Applet {
        name: "zte-iptv-omcproxy",
        entry: zte_iptv::main_zte_iptv_omcproxy,
    },
    Applet {
        name: "zte-iptv-msd",
        entry: zte_iptv::main_zte_iptv_msd,
    },
    Applet {
        name: "zte-iptv-ctl",
        entry: zte_iptv::main_zte_iptv_ctl,
    },
];

fn run(raw_args: &[String]) -> i32 {
    match dispatch::resolve(APPLETS, raw_args) {
        Action::Run { applet_index, argv } => (APPLETS[applet_index].entry)(&argv),
        Action::List => {
            let _ = io::stdout().write_all(dispatch::format_list(APPLETS).as_bytes());
            0
        }
        Action::Version => {
            let mut out = String::with_capacity(ENGINE_BANNER.len() + 1);
            out.push_str(ENGINE_BANNER);
            out.push('\n');
            let _ = io::stdout().write_all(out.as_bytes());
            0
        }
        Action::Help { exit_code, unknown } => {
            let msg = dispatch::format_usage(APPLETS, unknown.as_deref());
            if exit_code == 0 {
                let _ = io::stdout().write_all(msg.as_bytes());
            } else {
                let _ = io::stderr().write_all(msg.as_bytes());
            }
            exit_code
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let code = run(&args);
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registers_all_21_unique_applets() {
        assert_eq!(APPLETS.len(), 21);
        let expected = [
            "npu-qos",
            "client-limits",
            "zx279133-wan-ports",
            "cpupin",
            "sqm-npu-ctl",
            "sqm-npu-autorate",
            "zte-pon-calibrate",
            "zte-pond",
            "zte-pondctl",
            "pondctl",
            "zte-ponctl",
            "zte-pon-mgr",
            "zte-npu-status",
            "zte-mru",
            "zte-wifi7",
            "zte-fwslot",
            "zte-wlan-caldata",
            "zx-sec-ctl",
            "zte-iptv-omcproxy",
            "zte-iptv-msd",
            "zte-iptv-ctl",
        ];
        let names: HashSet<&str> = APPLETS.iter().map(|a| a.name).collect();
        assert_eq!(names.len(), 21);
        for name in expected {
            assert!(names.contains(name), "missing applet: {name}");
        }
    }
}
