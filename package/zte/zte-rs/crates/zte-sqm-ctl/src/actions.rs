// SPDX-License-Identifier: GPL-2.0-only
//! Policy lifecycle orchestration (`apply`, `start`, `reload`, `stop`,
//! `sync-mac-policy`, `oaf-reload`).

use std::fmt::Write as _;
use std::fs;
use std::os::raw::c_void;

use zte_sys::libc_ffi::{copy_str_to_buf, cstr_from_buf, ENOENT};
use zte_sys::uapi_npu::{
    zte_npu_client_req, zte_npu_clients_resp, zte_npu_qos_op_req, zte_npu_qos_status,
    ZTE_NPU_CTL_IOC_GET_CLIENTS, ZTE_NPU_CTL_IOC_GET_QOS_STATUS, ZTE_NPU_CTL_IOC_QOS_OP,
    ZTE_NPU_CTL_IOC_SET_CLIENT, ZTE_NPU_CTL_IOC_SYNC_WAN_PORTS, ZTE_NPU_CTL_MAX_CLIENTS,
    ZTE_NPU_CTL_VERSION, ZTE_NPU_QOS_F_MAC_LIMIT_ENABLED, ZTE_NPU_QOS_F_POLICE_ENABLED,
    ZTE_NPU_QOS_F_SQM_ENABLED, ZTE_NPU_QOS_MAX_SCHEDS, ZTE_NPU_QOS_MAX_SHAPERS,
    ZTE_NPU_QOS_OP_CLEAR_SCHED, ZTE_NPU_QOS_OP_CLEAR_SHAPER, ZTE_NPU_QOS_OP_SET_FLAGS,
    ZTE_NPU_QOS_OP_SET_SCHED, ZTE_NPU_QOS_OP_SET_SHAPER,
};

use crate::hist::{hist_load_uci_cfg, hist_lock_acquire, SQM_HIST_FLAG_PATH};
use crate::io_adapter::{
    box_zeroed, errno_desc, secure_zero, write_atomic, write_small_file, CtlIo,
};
use crate::json_views::{
    load_arp_table, load_dhcp_leases, load_ipv6_neigh, AUTORATE_STATE_PATH, SQM_UCI_PATH,
};
use crate::limits_cmd::cmd_hist_flush;
use crate::oaf::oaf_build_sqm_cmds;
use crate::parse::{format_mac_str, parse_mac_str, parse_weights_str, valid_ifname};
use crate::policy::{
    append_mac_nft_set_elements, build_apply_kcmd_prefix, build_autorate_args_content,
    build_mac_guard_sig, build_nft_table, collect_uci_mac_policies, compute_apply_params,
    compute_blocked_neigh_sig, dedup_effective_mac_policies, emit_kernel_mac_policy_line,
    find_client_limit_entry, find_static_host_limit, EffMacPol,
};
use crate::topology::{
    collect_lan_shaper_ports, collect_wan_phys_ports, is_companion_internal_port,
};
use crate::uci::UciDoc;

const AUTORATE_ARGS_PATH: &str = "/var/run/sqm-npu-autorate.args";
const MAC_GUARD_FLAG_PATH: &str = "/var/run/sqm-npu-mac-guard.enable";
const MAC_GUARD_STATE_PATH: &str = "/var/run/sqm-npu-mac-pol.state";
const DNSMASQ_SET_PATH: &str = "/tmp/dnsmasq.d/sqm-npu-sets.conf";

fn reconcile_orphan_mac_policers(io: &dyn CtlIo, doc: &UciDoc, skip_macs: &[[u8; 6]]) {
    let mut resp = box_zeroed::<zte_npu_clients_resp>();
    let cl_doc = UciDoc::load(io, "/etc/config/client_limits").ok();
    resp.version = ZTE_NPU_CTL_VERSION;
    if io
        .ctl_call(
            ZTE_NPU_CTL_IOC_GET_CLIENTS,
            &mut *resp as *mut _ as *mut c_void,
            false,
        )
        .is_ok()
    {
        let cnt = (resp.count as usize).min(ZTE_NPU_CTL_MAX_CLIENTS);
        for ce in &resp.entries[..cnt] {
            if skip_macs.iter().any(|m| m == &ce.mac) {
                continue;
            }
            let (sup_k, sdn_k) = find_static_host_limit(doc, &ce.mac);
            let mut want_up = (sup_k as u64) * 125;
            let mut want_dn = (sdn_k as u64) * 125;
            if want_up == 0 && want_dn == 0 {
                if let Some(ref cl) = cl_doc {
                    let (u, d) = find_client_limit_entry(cl, &ce.mac);
                    want_up = u;
                    want_dn = d;
                }
            }
            if ce.upload_bps != want_up || ce.download_bps != want_dn {
                let mut creq = zte_npu_client_req {
                    mac: ce.mac,
                    upload_bps: want_up,
                    download_bps: want_dn,
                    ..Default::default()
                };
                let _ = io.ctl_call(
                    ZTE_NPU_CTL_IOC_SET_CLIENT,
                    &mut creq as *mut _ as *mut c_void,
                    true,
                );
            }
        }
    }
}

fn sync_mac_policy_collect_and_apply_policers(
    io: &dyn CtlIo,
    doc: &UciDoc,
    eff: &[EffMacPol],
) {
    let cl_doc = UciDoc::load(io, "/etc/config/client_limits").ok();
    let mut eff_rates: Vec<(u64, u64)> = Vec::with_capacity(eff.len());
    let mut skip_macs: Vec<[u8; 6]> = Vec::with_capacity(eff.len());
    let mut need_mac_flag = false;

    for e in eff {
        skip_macs.push(e.mac);
        let (up_bps, dn_bps) = if e.act == 2 {
            ((e.up_k as u64) * 125, (e.dn_k as u64) * 125)
        } else {
            let (up_k, dn_k) = find_static_host_limit(doc, &e.mac);
            let mut u = (up_k as u64) * 125;
            let mut d = (dn_k as u64) * 125;
            if u == 0 && d == 0 {
                if let Some(ref cl) = cl_doc {
                    let (cu, cd) = find_client_limit_entry(cl, &e.mac);
                    u = cu;
                    d = cd;
                }
            }
            (u, d)
        };
        eff_rates.push((up_bps, dn_bps));
        if up_bps > 0 || dn_bps > 0 {
            need_mac_flag = true;
        }
    }

    if need_mac_flag {
        let mut fl = zte_npu_qos_op_req {
            version: ZTE_NPU_CTL_VERSION,
            op: ZTE_NPU_QOS_OP_SET_FLAGS,
            flags_mask: ZTE_NPU_QOS_F_MAC_LIMIT_ENABLED,
            flags_val: ZTE_NPU_QOS_F_MAC_LIMIT_ENABLED,
            ..Default::default()
        };
        if let Err(err) = io.ctl_call(
            ZTE_NPU_CTL_IOC_QOS_OP,
            &mut fl as *mut _ as *mut c_void,
            true,
        ) {
            io.write_stderr(&format!(
                "sqm-npu-ctl: enable mac_limit flag failed: {}\n",
                errno_desc(err)
            ));
        }
    }

    for (e, &(up_bps, dn_bps)) in eff.iter().zip(eff_rates.iter()) {
        let mut creq = zte_npu_client_req {
            mac: e.mac,
            upload_bps: up_bps,
            download_bps: dn_bps,
            ..Default::default()
        };
        if let Err(err) = io.ctl_call(
            ZTE_NPU_CTL_IOC_SET_CLIENT,
            &mut creq as *mut _ as *mut c_void,
            true,
        ) {
            if err != ENOENT {
                let ms = format_mac_str(&e.mac);
                io.write_stderr(&format!(
                    "sqm-npu-ctl: apply mac policer {} failed: {}\n",
                    ms,
                    errno_desc(err)
                ));
            }
        }
    }

    reconcile_orphan_mac_policers(io, doc, &skip_macs);
}

pub fn sync_mac_policy_runtime(
    io: &dyn CtlIo,
    opt_doc: Option<&UciDoc>,
    force_apply: bool,
) -> i32 {
    let owned_doc;
    let doc = match opt_doc {
        Some(d) => d,
        None => match UciDoc::load(io, SQM_UCI_PATH) {
            Ok(d) => {
                owned_doc = d;
                &owned_doc
            }
            Err(_) => return 0,
        },
    };

    let (tz_min, lt) = io.tz_offset_minutes();
    let cur_wday = lt.wday;
    let cur_min = lt.hour * 60 + lt.min;
    let pols = collect_uci_mac_policies(doc, cur_wday, cur_min);

    let wan = doc.find_named(Some("wan"), Some("wan"));
    let wan_en = wan.map(|w| w.get_bool("enabled", false)).unwrap_or(false);
    let is_smart = wan_en
        && wan
            .map(|w| !w.get("profile", "smart").eq_ignore_ascii_case("balanced"))
            .unwrap_or(false);
    if !wan_en && pols.is_empty() {
        return 0;
    }

    let (eff, has_block) = dedup_effective_mac_policies(&pols);
    let arps = if has_block {
        load_arp_table(io, 128)
    } else {
        Vec::new()
    };
    let leases = if has_block {
        load_dhcp_leases(io, 128)
    } else {
        Vec::new()
    };
    let neigh6 = if has_block {
        load_ipv6_neigh(io, 128)
    } else {
        Vec::new()
    };
    let (nh_sum, nh_xor) = if has_block {
        compute_blocked_neigh_sig(&eff, &arps, &leases, &neigh6)
    } else {
        (0, 0)
    };

    let sig_buf = build_mac_guard_sig(tz_min, nh_sum, nh_xor, &eff, &pols);
    let st_path = io.resolve_path(MAC_GUARD_STATE_PATH);
    if !force_apply {
        if let Ok(old) = fs::read(&st_path) {
            if old.len() <= 131_072 && old == sig_buf.as_bytes() {
                return 0;
            }
        }
    }

    // 1. Sync kernel timezone offset & MAC L7/time rules
    {
        let mut kb = String::with_capacity(1024);
        let _ = write!(kb, "config tz_offset_min={tz_min}\nmac-policy clear\n");
        for p in &pols {
            if !is_smart && p.action != 1 {
                continue;
            }
            emit_kernel_mac_policy_line(&mut kb, p);
        }
        let _ = io.sqm_cmd(&kb);
    }

    // 2. Apply MAC policers & clear orphans
    sync_mac_policy_collect_and_apply_policers(io, doc, &eff);

    // 3. Single-transaction atomic flush + add on nftables MAC sets
    if io.root_prefix().is_some() || io.path_executable("/usr/sbin/nft") {
        let mut nb = String::with_capacity(1024);
        nb.push_str(
            "flush set inet zte_sqm zte_mac_block\n\
             flush set inet zte_sqm zte_block_ip4\n\
             flush set inet zte_sqm zte_block_ip6\n\
             flush set inet zte_sqm zte_mac_noquic\n\
             flush set inet zte_sqm zte_mac_nodoh\n",
        );
        if is_smart {
            nb.push_str("flush set inet zte_sqm zte_mac_vip\n");
        }
        append_mac_nft_set_elements(&mut nb, &eff, &arps, &leases, &neigh6, is_smart);
        let _ = io.exec_pipe_stdin(&["/usr/sbin/nft", "-f", "-"], nb.as_bytes());
    }

    let _ = write_atomic(&st_path, sig_buf.as_bytes(), false);
    0
}

fn sync_dnsmasq_sets(io: &dyn CtlIo, enable_dns: bool, dnsmasq_rules: Option<&str>) {
    let target = io.resolve_path(DNSMASQ_SET_PATH);
    let rules = dnsmasq_rules.unwrap_or("");

    if !enable_dns || rules.is_empty() {
        if fs::remove_file(&target).is_ok()
            && io.root_prefix().is_none()
            && io.path_executable("/etc/init.d/dnsmasq")
        {
            let _ = io.exec_capture(&["/etc/init.d/dnsmasq", "reload"]);
        }
        return;
    }

    if io.root_prefix().is_none() && io.path_executable("/usr/sbin/dnsmasq") {
        let has_nftset = io
            .exec_capture(&["/usr/sbin/dnsmasq", "-v"])
            .map(|out| out.contains(" nftset"))
            .unwrap_or(false);
        if !has_nftset {
            let _ = fs::remove_file(&target);
            return;
        }
    }

    if let Ok(old) = fs::read(&target) {
        if old == rules.as_bytes() {
            return;
        }
    }

    if write_atomic(&target, rules.as_bytes(), false).is_err() {
        return;
    }

    if io.root_prefix().is_none() && io.path_executable("/etc/init.d/dnsmasq") {
        let _ = io.exec_capture(&["/etc/init.d/dnsmasq", "reload"]);
    }
}

pub fn cmd_oaf_reload(io: &dyn CtlIo) -> i32 {
    let mut sq_enabled = false;
    let mut is_smart = false;
    let mut en_builtin = false;
    let mut en_custom = false;
    let mut en_dns = false;

    if let Ok(doc) = UciDoc::load(io, SQM_UCI_PATH) {
        if let Some(wan) = doc.find_named(Some("wan"), Some("wan")) {
            sq_enabled = wan.get_bool("enabled", false);
            is_smart = sq_enabled && !wan.get("profile", "smart").eq_ignore_ascii_case("balanced");
            if is_smart {
                en_builtin = wan.get_bool("enable_oaf_sigs", true);
                en_custom = wan.get_bool("enable_custom_oaf", true);
                en_dns = wan.get_bool("enable_dns_sets", true);
            }
        }
    }

    if !sq_enabled || !is_smart {
        let mut dummy = String::new();
        let _ = oaf_build_sqm_cmds(io, None, false, None, true, &mut dummy, None);
        let _ = io.sqm_cmd("domain clear\nsig clear\n");
        sync_dnsmasq_sets(io, false, None);
        return 0;
    }

    let mut cmds = String::with_capacity(4096);
    let mut dns = String::with_capacity(2048);
    let mut rc = oaf_build_sqm_cmds(io, None, en_builtin, None, en_custom, &mut cmds, Some(&mut dns));
    if rc.is_ok() && !cmds.is_empty() {
        rc = io.sqm_cmd(&cmds).map(|_| Default::default());
    }
    if rc.is_ok() {
        sync_dnsmasq_sets(io, en_dns, Some(&dns));
    }
    unsafe { secure_zero(cmds.as_bytes_mut()) };
    if rc.is_ok() {
        0
    } else {
        1
    }
}

fn reapply_saved_host_limits(io: &dyn CtlIo, doc: &UciDoc) {
    let mut any = false;
    for s in &doc.secs {
        if s.stype != "host_limit" {
            continue;
        }
        let Some(mac) = parse_mac_str(s.get("mac", "")) else {
            continue;
        };
        let up_k = s.get_u32("up_kbps", 0);
        let dn_k = s.get_u32("down_kbps", 0);
        if up_k == 0 && dn_k == 0 {
            continue;
        }
        if !any {
            let mut fl = zte_npu_qos_op_req {
                version: ZTE_NPU_CTL_VERSION,
                op: ZTE_NPU_QOS_OP_SET_FLAGS,
                flags_mask: ZTE_NPU_QOS_F_MAC_LIMIT_ENABLED,
                flags_val: ZTE_NPU_QOS_F_MAC_LIMIT_ENABLED,
                ..Default::default()
            };
            if let Err(err) = io.ctl_call(
                ZTE_NPU_CTL_IOC_QOS_OP,
                &mut fl as *mut _ as *mut c_void,
                true,
            ) {
                io.write_stderr(&format!(
                    "sqm-npu-ctl: enable mac_limit flag failed: {}\n",
                    errno_desc(err)
                ));
            }
            any = true;
        }
        let mut creq = zte_npu_client_req {
            mac,
            upload_bps: (up_k as u64) * 125,
            download_bps: (dn_k as u64) * 125,
            ..Default::default()
        };
        if let Err(err) = io.ctl_call(
            ZTE_NPU_CTL_IOC_SET_CLIENT,
            &mut creq as *mut _ as *mut c_void,
            true,
        ) {
            if err != ENOENT {
                io.write_stderr(&format!(
                    "sqm-npu-ctl: reapply host_limit {} failed: {}\n",
                    format_mac_str(&mac),
                    errno_desc(err)
                ));
            }
        }
    }
}

pub fn cmd_stop_policy(io: &dyn CtlIo) -> i32 {
    {
        let _lock = hist_lock_acquire(io);
        let _ = cmd_hist_flush(io, true, false, false);
        let _ = fs::remove_file(io.resolve_path(SQM_HIST_FLAG_PATH));
    }

    let _ = fs::remove_file(io.resolve_path(AUTORATE_ARGS_PATH));
    let _ = fs::remove_file(io.resolve_path(AUTORATE_STATE_PATH));
    let _ = fs::remove_file(io.resolve_path(MAC_GUARD_FLAG_PATH));
    let _ = fs::remove_file(io.resolve_path(MAC_GUARD_STATE_PATH));
    sync_dnsmasq_sets(io, false, None);

    if io.root_prefix().is_some() || io.path_executable("/usr/sbin/nft") {
        let del_nft = b"table inet zte_sqm\ndelete table inet zte_sqm\n";
        let _ = io.exec_pipe_stdin(&["/usr/sbin/nft", "-f", "-"], del_nft);
    }

    let _ = io.sqm_cmd("mac-policy clear\nflow-cap clear\nenable 0\n");

    let mut qst = box_zeroed::<zte_npu_qos_status>();
    qst.version = ZTE_NPU_CTL_VERSION;
    if io
        .ctl_call(
            ZTE_NPU_CTL_IOC_GET_QOS_STATUS,
            &mut *qst as *mut _ as *mut c_void,
            false,
        )
        .is_ok()
    {
        let scnt = (qst.shaper_count as usize).min(ZTE_NPU_QOS_MAX_SHAPERS);
        for sh in &qst.shapers[..scnt] {
            let mut op = zte_npu_qos_op_req {
                version: ZTE_NPU_CTL_VERSION,
                op: ZTE_NPU_QOS_OP_CLEAR_SHAPER,
                queue: sh.queue,
                ifname: sh.ifname,
                ..Default::default()
            };
            let _ = io.ctl_call(
                ZTE_NPU_CTL_IOC_QOS_OP,
                &mut op as *mut _ as *mut c_void,
                true,
            );
        }
        let sccnt = (qst.sched_count as usize).min(ZTE_NPU_QOS_MAX_SCHEDS);
        for sc in &qst.scheds[..sccnt] {
            let mut op = zte_npu_qos_op_req {
                version: ZTE_NPU_CTL_VERSION,
                op: ZTE_NPU_QOS_OP_CLEAR_SCHED,
                ifname: sc.ifname,
                ..Default::default()
            };
            let _ = io.ctl_call(
                ZTE_NPU_CTL_IOC_QOS_OP,
                &mut op as *mut _ as *mut c_void,
                true,
            );
        }
    }

    let mut fl = zte_npu_qos_op_req {
        version: ZTE_NPU_CTL_VERSION,
        op: ZTE_NPU_QOS_OP_SET_FLAGS,
        flags_mask: ZTE_NPU_QOS_F_SQM_ENABLED | ZTE_NPU_QOS_F_POLICE_ENABLED,
        flags_val: 0,
        ..Default::default()
    };
    let _ = io.ctl_call(
        ZTE_NPU_CTL_IOC_QOS_OP,
        &mut fl as *mut _ as *mut c_void,
        true,
    );
    0
}

pub fn cmd_apply_policy(io: &dyn CtlIo, notify_procd: bool) -> i32 {
    let Ok(doc) = UciDoc::load(io, SQM_UCI_PATH) else {
        return cmd_stop_policy(io);
    };
    let Some(wan) = doc.find_named(Some("wan"), Some("wan")) else {
        let _ = cmd_stop_policy(io);
        reconcile_orphan_mac_policers(io, &doc, &[]);
        reapply_saved_host_limits(io, &doc);
        if notify_procd && io.root_prefix().is_none() && io.path_executable("/etc/init.d/sqm-npu") {
            let _ = io.exec_capture_env(
                &["/etc/init.d/sqm-npu", "reload"],
                "SQM_NPU_SKIP_APPLY",
                "1",
            );
        }
        return 0;
    };
    if !wan.get_bool("enabled", false) {
        let _ = cmd_stop_policy(io);
        reconcile_orphan_mac_policers(io, &doc, &[]);
        reapply_saved_host_limits(io, &doc);
        if notify_procd && io.root_prefix().is_none() && io.path_executable("/etc/init.d/sqm-npu") {
            let _ = io.exec_capture_env(
                &["/etc/init.d/sqm-npu", "reload"],
                "SQM_NPU_SKIP_APPLY",
                "1",
            );
        }
        return 0;
    }

    let mut wreq = collect_wan_phys_ports(io);
    let _ = io.ctl_call(
        ZTE_NPU_CTL_IOC_SYNC_WAN_PORTS,
        &mut wreq as *mut _ as *mut c_void,
        true,
    );

    let mut cfg_wan = wan.get("wan_ifname", "");
    if !cfg_wan.is_empty() && cfg_wan != "auto" {
        if !valid_ifname(cfg_wan) || is_companion_internal_port(io, cfg_wan) {
            io.write_stderr(&format!(
                "sqm-npu-ctl: invalid wan_ifname '{cfg_wan}', falling back to auto\n"
            ));
            cfg_wan = "auto";
        }
    }

    let first_wreq = if wreq.count > 0 {
        let s = cstr_from_buf(&wreq.ifnames[0]);
        if valid_ifname(s) {
            Some(s.to_string())
        } else {
            None
        }
    } else {
        None
    };

    let (wan_l3, wan_phys) = if !cfg_wan.is_empty() && cfg_wan != "auto" {
        let l3 = cfg_wan.to_string();
        let mut phys = cfg_wan.split('.').next().unwrap_or(cfg_wan).to_string();
        if phys.starts_with("pppoe-") {
            if let Some(ref fw) = first_wreq {
                phys = fw.clone();
            }
        }
        (l3, phys)
    } else if let Some(ref fw) = first_wreq {
        (fw.clone(), fw.clone())
    } else {
        ("auto".to_string(), "wan".to_string())
    };

    let params = compute_apply_params(wan);
    let strict_q0 = params.is_smart && wan.get_bool("strict_q0", false);
    let (weights, _) = parse_weights_str(wan.get_opt("wan_weights"));

    let mut was_sqm_enabled = false;
    {
        let mut qst = box_zeroed::<zte_npu_qos_status>();
        qst.version = ZTE_NPU_CTL_VERSION;
        if io
            .ctl_call(
                ZTE_NPU_CTL_IOC_GET_QOS_STATUS,
                &mut *qst as *mut _ as *mut c_void,
                false,
            )
            .is_ok()
        {
            was_sqm_enabled = (qst.flags & ZTE_NPU_QOS_F_SQM_ENABLED) != 0;
        }
    }

    // 0. Build OAF/DPI & kernel SQM command payload BEFORE mutating hardware shapers/schedulers
    let (tz_min, lt) = io.tz_offset_minutes();
    let pols = collect_uci_mac_policies(&doc, lt.wday, lt.hour * 60 + lt.min);
    let (eff, has_block) = dedup_effective_mac_policies(&pols);

    let en_oaf = params.is_smart && wan.get_bool("enable_oaf_sigs", true);
    let en_cust = params.is_smart && wan.get_bool("enable_custom_oaf", true);
    let en_dns = params.is_smart && wan.get_bool("enable_dns_sets", true);
    let mut dns_buf = String::with_capacity(4096);
    let mut oaf_ok = true;

    let mut err = 0i32;
    let mut kcmd = {
        let mut stderr_cb = |msg: &str| io.write_stderr(msg);
        build_apply_kcmd_prefix(&doc, wan, &params, &wan_l3, tz_min, &pols, &mut stderr_cb)
    };
    {
        let mut oaf_cmd = String::with_capacity(4096);
        match oaf_build_sqm_cmds(io, None, en_oaf, None, en_cust, &mut oaf_cmd, Some(&mut dns_buf))
        {
            Ok(_) => {
                if !oaf_cmd.is_empty() {
                    kcmd.push_str(&oaf_cmd);
                }
            }
            Err(oaf_err) => {
                oaf_ok = false;
                io.write_stderr(&format!(
                    "sqm-npu-ctl: OAF rule build failed ({}), preserving active kernel DPI rules\n",
                    errno_desc(oaf_err)
                ));
                err = 1;
            }
        }
        unsafe { secure_zero(oaf_cmd.as_bytes_mut()) };
    }

    // 1. Stage WAN upload shaper, Q0 safety cap, and Q0..Q7 scheduler BEFORE enabling SQM
    if err == 0 && !wan_phys.is_empty() {
        let mut op = zte_npu_qos_op_req {
            version: ZTE_NPU_CTL_VERSION,
            queue: 8,
            ..Default::default()
        };
        copy_str_to_buf(&mut op.ifname, &wan_phys);

        if params.upload > 0 {
            op.op = ZTE_NPU_QOS_OP_SET_SHAPER;
            op.rate_kbps = params.upload;
            if let Err(rc) = io.ctl_call(
                ZTE_NPU_CTL_IOC_QOS_OP,
                &mut op as *mut _ as *mut c_void,
                true,
            ) {
                io.write_stderr(&format!(
                    "sqm-npu-ctl: wan shaper {} ({} kbps) failed: {}\n",
                    wan_phys,
                    params.upload,
                    errno_desc(rc)
                ));
                err = 1;
            }
            let q0_pct = wan.get_u32("q0_cap_percent", 25).min(100);
            let q0_kbps = ((params.upload as u64 * q0_pct as u64) / 100) as u32;
            if err == 0 && params.is_smart && q0_kbps >= 64 {
                op.queue = 0;
                op.rate_kbps = q0_kbps;
                if let Err(rc) = io.ctl_call(
                    ZTE_NPU_CTL_IOC_QOS_OP,
                    &mut op as *mut _ as *mut c_void,
                    true,
                ) {
                    io.write_stderr(&format!(
                        "sqm-npu-ctl: wan q0 cap {} ({} kbps) failed: {}\n",
                        wan_phys,
                        q0_kbps,
                        errno_desc(rc)
                    ));
                    err = 1;
                }
            } else if err == 0 {
                op.op = ZTE_NPU_QOS_OP_CLEAR_SHAPER;
                op.queue = 0;
                let _ = io.ctl_call(
                    ZTE_NPU_CTL_IOC_QOS_OP,
                    &mut op as *mut _ as *mut c_void,
                    true,
                );
            }
        } else {
            op.op = ZTE_NPU_QOS_OP_CLEAR_SHAPER;
            let _ = io.ctl_call(
                ZTE_NPU_CTL_IOC_QOS_OP,
                &mut op as *mut _ as *mut c_void,
                true,
            );
            op.queue = 0;
            let _ = io.ctl_call(
                ZTE_NPU_CTL_IOC_QOS_OP,
                &mut op as *mut _ as *mut c_void,
                true,
            );
        }

        if err == 0 {
            let mut sop = zte_npu_qos_op_req {
                version: ZTE_NPU_CTL_VERSION,
                op: ZTE_NPU_QOS_OP_SET_SCHED,
                strict_queue: if strict_q0 { 0 } else { 8 },
                weights: if params.is_smart { weights } else { [4096; 8] },
                ..Default::default()
            };
            copy_str_to_buf(&mut sop.ifname, &wan_phys);
            if let Err(rc) = io.ctl_call(
                ZTE_NPU_CTL_IOC_QOS_OP,
                &mut sop as *mut _ as *mut c_void,
                true,
            ) {
                io.write_stderr(&format!(
                    "sqm-npu-ctl: wan sched {} failed: {}\n",
                    wan_phys,
                    errno_desc(rc)
                ));
                err = 1;
            }
        }
    }

    // 2. Stage LAN downstream shapers & Q0..Q7 schedulers
    let lan_ports = collect_lan_shaper_ports(io, &wan_phys, &wreq);
    for lp in &lan_ports {
        if err != 0 {
            break;
        }
        let mut op = zte_npu_qos_op_req {
            version: ZTE_NPU_CTL_VERSION,
            queue: 8,
            ..Default::default()
        };
        copy_str_to_buf(&mut op.ifname, lp);
        if params.download > 0 {
            op.op = ZTE_NPU_QOS_OP_SET_SHAPER;
            op.rate_kbps = params.download;
            if let Err(rc) = io.ctl_call(
                ZTE_NPU_CTL_IOC_QOS_OP,
                &mut op as *mut _ as *mut c_void,
                true,
            ) {
                io.write_stderr(&format!(
                    "sqm-npu-ctl: lan shaper {} ({} kbps) failed: {}\n",
                    lp,
                    params.download,
                    errno_desc(rc)
                ));
                err = 1;
                break;
            }
        } else {
            op.op = ZTE_NPU_QOS_OP_CLEAR_SHAPER;
            let _ = io.ctl_call(
                ZTE_NPU_CTL_IOC_QOS_OP,
                &mut op as *mut _ as *mut c_void,
                true,
            );
        }

        let mut sop = zte_npu_qos_op_req {
            version: ZTE_NPU_CTL_VERSION,
            op: ZTE_NPU_QOS_OP_SET_SCHED,
            strict_queue: if strict_q0 { 0 } else { 8 },
            weights: if params.is_smart { weights } else { [4096; 8] },
            ..Default::default()
        };
        copy_str_to_buf(&mut sop.ifname, lp);
        if let Err(rc) = io.ctl_call(
            ZTE_NPU_CTL_IOC_QOS_OP,
            &mut sop as *mut _ as *mut c_void,
            true,
        ) {
            io.write_stderr(&format!(
                "sqm-npu-ctl: lan sched {} failed: {}\n",
                lp,
                errno_desc(rc)
            ));
            err = 1;
            break;
        }
    }

    // 3. Stage OAF rules, whitelist & MAC time-window rules into kernel BEFORE enabling nf_sqm
    if err == 0 {
        if let Err(rc) = io.sqm_cmd(&kcmd) {
            io.write_stderr(&format!(
                "sqm-npu-ctl: kernel sqm config failed: {}\n",
                errno_desc(rc)
            ));
            err = 1;
        }
    }
    unsafe { secure_zero(kcmd.as_bytes_mut()) };

    // 4. Single-transaction atomic `nft -f -`
    let gf_path = io.resolve_path(MAC_GUARD_FLAG_PATH);
    let hf_path = io.resolve_path(SQM_HIST_FLAG_PATH);
    let (hist_enabled, hist_flush_min, hist_retain_days) = hist_load_uci_cfg(io, Some(&doc));

    if err == 0 && (params.is_smart || has_block || !pols.is_empty()) {
        let arps = if has_block {
            load_arp_table(io, 128)
        } else {
            Vec::new()
        };
        let leases = if has_block {
            load_dhcp_leases(io, 128)
        } else {
            Vec::new()
        };
        let neigh6 = if has_block {
            load_ipv6_neigh(io, 128)
        } else {
            Vec::new()
        };
        let (nh_sum, nh_xor) = if has_block {
            compute_blocked_neigh_sig(&eff, &arps, &leases, &neigh6)
        } else {
            (0, 0)
        };
        let mut stderr_cb = |msg: &str| io.write_stderr(msg);
        let nb = build_nft_table(
            Some(&doc),
            Some(wan),
            params.is_smart,
            &eff,
            &arps,
            &leases,
            &neigh6,
            &mut stderr_cb,
        );
        if io.root_prefix().is_some() || io.path_executable("/usr/sbin/nft") {
            if let Err(rc) = io.exec_pipe_stdin(&["/usr/sbin/nft", "-f", "-"], nb.as_bytes()) {
                io.write_stderr(&format!(
                    "sqm-npu-ctl: nft apply failed: {}\n",
                    errno_desc(rc)
                ));
                err = 1;
            }
        }
        if err == 0 {
            let sig_buf = build_mac_guard_sig(tz_min, nh_sum, nh_xor, &eff, &pols);
            let _ = write_atomic(
                &io.resolve_path(MAC_GUARD_STATE_PATH),
                sig_buf.as_bytes(),
                false,
            );
        }
    } else if err == 0 {
        let _ = fs::remove_file(&gf_path);
        let _ = fs::remove_file(&hf_path);
        if io.root_prefix().is_some() || io.path_executable("/usr/sbin/nft") {
            let del_nft = b"table inet zte_sqm\ndelete table inet zte_sqm\n";
            let _ = io.exec_pipe_stdin(&["/usr/sbin/nft", "-f", "-"], del_nft);
        }
    }

    // 5. Activate NPU hardware SQM + PLCR-4K + PPU hooks and nf_sqm enabled=1
    if err == 0 {
        let mut fl = zte_npu_qos_op_req {
            version: ZTE_NPU_CTL_VERSION,
            op: ZTE_NPU_QOS_OP_SET_FLAGS,
            flags_mask: ZTE_NPU_QOS_F_SQM_ENABLED | ZTE_NPU_QOS_F_POLICE_ENABLED,
            flags_val: ZTE_NPU_QOS_F_SQM_ENABLED | ZTE_NPU_QOS_F_POLICE_ENABLED,
            ..Default::default()
        };
        if let Err(rc) = io.ctl_call(
            ZTE_NPU_CTL_IOC_QOS_OP,
            &mut fl as *mut _ as *mut c_void,
            true,
        ) {
            io.write_stderr(&format!(
                "sqm-npu-ctl: enable qos flags failed: {}\n",
                errno_desc(rc)
            ));
            err = 1;
        } else if params.is_smart {
            if let Err(rc) = io.sqm_cmd("enable 1\n") {
                io.write_stderr(&format!(
                    "sqm-npu-ctl: enable nf_sqm failed: {}\n",
                    errno_desc(rc)
                ));
                err = 1;
                if !was_sqm_enabled {
                    fl.flags_val = 0;
                    let _ = io.ctl_call(
                        ZTE_NPU_CTL_IOC_QOS_OP,
                        &mut fl as *mut _ as *mut c_void,
                        true,
                    );
                }
            }
        }
    }

    // 6. Re-apply persistent MAC host limits & MAC policers AFTER SQM activation
    if err == 0 {
        reapply_saved_host_limits(io, &doc);
        if params.is_smart || !pols.is_empty() {
            sync_mac_policy_collect_and_apply_policers(io, &doc, &eff);
        } else {
            reconcile_orphan_mac_policers(io, &doc, &[]);
        }
    }

    if err != 0 && !was_sqm_enabled {
        // Explicit rollback of Step 1/2 staged WAN/LAN shapers & schedulers before full stop cleanup,
        // ensuring zero half-configured weights/caps even if GET_QOS_STATUS misses a port.
        if !wan_phys.is_empty() {
            let mut rop = zte_npu_qos_op_req {
                version: ZTE_NPU_CTL_VERSION,
                op: ZTE_NPU_QOS_OP_CLEAR_SHAPER,
                queue: 8,
                ..Default::default()
            };
            copy_str_to_buf(&mut rop.ifname, &wan_phys);
            let _ = io.ctl_call(ZTE_NPU_CTL_IOC_QOS_OP, &mut rop as *mut _ as *mut c_void, true);
            rop.queue = 0;
            let _ = io.ctl_call(ZTE_NPU_CTL_IOC_QOS_OP, &mut rop as *mut _ as *mut c_void, true);
            rop.op = ZTE_NPU_QOS_OP_CLEAR_SCHED;
            let _ = io.ctl_call(ZTE_NPU_CTL_IOC_QOS_OP, &mut rop as *mut _ as *mut c_void, true);
        }
        for lp in &lan_ports {
            let mut rop = zte_npu_qos_op_req {
                version: ZTE_NPU_CTL_VERSION,
                op: ZTE_NPU_QOS_OP_CLEAR_SHAPER,
                queue: 8,
                ..Default::default()
            };
            copy_str_to_buf(&mut rop.ifname, lp);
            let _ = io.ctl_call(ZTE_NPU_CTL_IOC_QOS_OP, &mut rop as *mut _ as *mut c_void, true);
            rop.op = ZTE_NPU_QOS_OP_CLEAR_SCHED;
            let _ = io.ctl_call(ZTE_NPU_CTL_IOC_QOS_OP, &mut rop as *mut _ as *mut c_void, true);
        }
        let _ = cmd_stop_policy(io);
        return err;
    }

    if err == 0 {
        if params.is_smart && oaf_ok {
            sync_dnsmasq_sets(io, en_dns, Some(&dns_buf));
        } else if !params.is_smart {
            sync_dnsmasq_sets(io, false, None);
        }

        if (params.is_smart || has_block) && !pols.is_empty() {
            write_small_file(&gf_path, &format!("{}\n", pols.len()));
        } else {
            let _ = fs::remove_file(&gf_path);
        }

        if params.is_smart && hist_enabled {
            write_small_file(&hf_path, &format!("{hist_flush_min} {hist_retain_days}\n"));
        } else {
            let _ = fs::remove_file(&hf_path);
        }
    }

    // 7. Write autorate supervisor parameters if autorate is enabled
    let ar_path = io.resolve_path(AUTORATE_ARGS_PATH);
    if let Some(ar_content) = build_autorate_args_content(wan, &params, &wan_phys, &lan_ports) {
        write_small_file(&ar_path, &ar_content);
    } else {
        let _ = fs::remove_file(&ar_path);
    }

    if notify_procd && io.root_prefix().is_none() && io.path_executable("/etc/init.d/sqm-npu") {
        let _ = io.exec_capture_env(
            &["/etc/init.d/sqm-npu", "reload"],
            "SQM_NPU_SKIP_APPLY",
            "1",
        );
    }
    err
}
