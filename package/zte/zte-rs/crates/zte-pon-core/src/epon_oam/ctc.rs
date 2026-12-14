// SPDX-License-Identifier: GPL-2.0-only
//! CTC 2.0/2.1/3.0 Extended OAM handlers (Opcode `0x01` Get, `0x03` Set,
//! `0x05` LOID Auth, `0x09` Triple Churning) decoupled over [`OamTransport`].

use crate::crypto::secure_zero;
use crate::epon_oam::proto::{
    epon_auth_is_mac_only, epon_auth_skip_loid, epon_maybe_mark_service_ready, pad_fixed_ascii,
    put_be16, put_be32, rd_be16, rd_be32, send_oam_pdu, OamTransport,
};
use crate::types::{auth_meaning_str, PonRuntimeState, LOG_ERR, LOG_NOTICE, LOG_WARNING};
use zte_sys::uapi_pon::{
    zte_pon_epon_churning, zte_pon_epon_ctrl, zte_pon_flow, ZTE_PON_EPON_CTRL_F_FEC_TX,
    ZTE_PON_EPON_CTRL_F_SILENCE, ZTE_PON_EPON_CTRL_F_WAN_EN, ZTE_PON_MAX_FLOWS,
    ZTE_PON_MODE_10GEPON_SYM, ZTE_PON_MODE_EPON, ZTE_PON_VLAN_PASS, ZTE_PON_VLAN_TRANSLATE,
};

fn oam_add_flow(ctx: &mut PonRuntimeState, u_vid: u16, a_vid: u16, vlan_act: u8) {
    if ctx
        .flows
        .iter()
        .any(|f| f.uni_vid == u_vid && f.ani_vid == a_vid && f.vlan_act == vlan_act)
    {
        return;
    }
    if ctx.flows.len() >= ZTE_PON_MAX_FLOWS {
        return;
    }
    ctx.flows.push(zte_pon_flow {
        alloc_id: 0,
        gem_id: 0,
        uni_vid: u_vid,
        ani_vid: a_vid,
        pbit_mask: 0xff,
        vlan_act,
        multicast: 0,
        aes_enable: 0,
    });
    ctx.vlan_rule_count = ctx.vlan_rule_count.saturating_add(1);
}

#[inline]
fn is_obj_context(branch: u8) -> bool {
    branch == 0x36 || branch == 0x37
}

fn handle_ctc_churning<T: OamTransport>(ctx: &mut PonRuntimeState, tx: &mut T, p: &[u8]) {
    if p.len() < 6 {
        return;
    }
    let ch_code = p[4];
    if ch_code != 0x00 {
        // Only handle New_Key_Request
        return;
    }

    let in_idx = p[5] & 1;
    let out_idx = in_idx ^ 1;
    let key_len: usize = if ctx.cfg.pon_mode == ZTE_PON_MODE_EPON {
        3
    } else {
        9
    };

    if !ctx.oam_churning_valid || ctx.oam_churning_last_req_idx != in_idx {
        let mut new_key = [0u8; 9];
        tx.fill_random(&mut new_key[..key_len]);
        ctx.oam_churning_key[..key_len].copy_from_slice(&new_key[..key_len]);
        secure_zero(&mut new_key);
        ctx.oam_churning_last_req_idx = in_idx;
        ctx.oam_churning_key_idx = out_idx;
        ctx.oam_churning_valid = true;
    }

    // Program hardware MAC key BEFORE replying to OLT (OEM oamkernel.ko)
    let mut ch = zte_pon_epon_churning {
        llid_idx: 0,
        key_idx: out_idx,
        key_len: key_len as u8,
        mode: 0, // Triple Churning
        key: [0u8; 16],
    };
    ch.key[..key_len].copy_from_slice(&ctx.oam_churning_key[..key_len]);
    if let Err(err) = tx.set_churning(ctx, &ch) {
        let now = tx.mono_ms();
        ctx.log_event_prio(
            LOG_ERR,
            "oam",
            format!("EPON churning ioctl failed: errno={err}"),
            now,
        );
    }
    secure_zero(&mut ch.key);

    let mut resp = [0u8; 32];
    resp[0..3].copy_from_slice(&p[0..3]);
    resp[3] = 0x09; // CTC Churning
    resp[4] = 0x01; // New_Churning_Key
    resp[5] = out_idx;
    resp[6..6 + key_len].copy_from_slice(&ctx.oam_churning_key[..key_len]);
    send_oam_pdu(ctx, tx, 0x0050, 0xfe, &resp[..6 + key_len]);
    secure_zero(&mut resp);

    ctx.oam_churning_cnt = ctx.oam_churning_cnt.wrapping_add(1);
    let total = ctx.oam_churning_cnt;
    ctx.log_event(
        "oam",
        format!("CTC Triple Churning key_idx={out_idx} ({key_len}B, total={total})"),
    );
    epon_maybe_mark_service_ready(ctx, tx, "ctc_churning");
}

fn handle_ctc_auth<T: OamTransport>(ctx: &mut PonRuntimeState, tx: &mut T, p: &[u8]) {
    if p.len() < 7 {
        return;
    }
    let auth_code = p[4];

    if auth_code == 0x01 && p.len() >= 8 {
        let req_type = p[7];
        let mut resp = [0u8; 64];
        resp[0..3].copy_from_slice(&p[0..3]);
        resp[3] = 0x05; // CTC ONU Authentication

        if req_type == 0x01 {
            if epon_auth_skip_loid(ctx) {
                resp[4] = 0x02; // Auth Response
                put_be16(&mut resp[5..7], 2);
                resp[7] = 0x02; // Auth_Type: NAK
                resp[8] = 0x00; // Desired_Auth_Type: none/MAC
                send_oam_pdu(ctx, tx, 0x0050, 0xfe, &resp[..9]);
                let mode_why = if epon_auth_is_mac_only(ctx) {
                    "epon_auth_mode=mac"
                } else {
                    "empty LOID in auto mode"
                };
                let now = tx.mono_ms();
                ctx.log_event_prio(
                    LOG_NOTICE,
                    "oam",
                    format!(
                        "CTC LOID auth declined ({mode_why}): sent NAK desire=0x00 for MAC auth"
                    ),
                    now,
                );
            } else {
                resp[4] = 0x02; // Auth Response
                put_be16(&mut resp[5..7], 37);
                resp[7] = 0x01; // LOID + Password
                pad_fixed_ascii(&mut resp[8..32], &ctx.cfg.loid);
                pad_fixed_ascii(&mut resp[32..44], &ctx.cfg.loid_passwd);
                send_oam_pdu(ctx, tx, 0x0050, 0xfe, &resp[..44]);
                secure_zero(&mut resp);
                let loid_disp = if ctx.cfg.loid.is_empty() {
                    "-"
                } else {
                    &ctx.cfg.loid
                };
                ctx.log_event(
                    "oam",
                    format!("CTC LOID auth response sent (loid={loid_disp})"),
                );
            }
        } else {
            // Reject unsupported auth type via CTC 2.1/3.0 Auth Response NAK
            resp[4] = 0x02;
            put_be16(&mut resp[5..7], 2);
            resp[7] = 0x02; // NAK
            resp[8] = 0x01; // Desired_Auth_Type: LOID
            send_oam_pdu(ctx, tx, 0x0050, 0xfe, &resp[..9]);
            ctx.log_event(
                "oam",
                format!("CTC auth NAK sent (req_type=0x{req_type:02x} -> desire=0x01)"),
            );
        }
    } else if auth_code == 0x03 {
        // CTC Auth Success (standard Length=0x0000 -> 7B, or 8B with 0x00)
        let alen = rd_be16(&p[5..7]);
        let ok = alen == 0 || (p.len() >= 8 && p[7] == 0x00);
        let now = tx.mono_ms();

        if ok {
            ctx.auth_status = 1;
            ctx.auth_status_dirty = true;
            ctx.service_ready = true;
            ctx.datapath_dirty = true;
            ctx.datapath_due_ms = now;
            ctx.backend_state = String::from("ready");

            let ctrl = zte_pon_epon_ctrl {
                flags: ZTE_PON_EPON_CTRL_F_WAN_EN,
                wan_en: 1,
                ..Default::default()
            };
            let _ = tx.set_epon_ctrl(ctx, &ctrl);
            ctx.log_event_prio(LOG_NOTICE, "oam", "CTC LOID auth SUCCESS", now);
        } else {
            let fail = if p.len() >= 8 { p[7] } else { 0xff };
            ctx.auth_status = match fail {
                1 => 2,
                2 => 3,
                _ => 4,
            };
            ctx.auth_status_dirty = true;
            ctx.backend_state = String::from("auth_failed");
            ctx.log_event_prio(
                LOG_WARNING,
                "oam",
                format!("CTC LOID auth failed code=0x03 fail={fail}"),
                now,
            );
        }
    } else if auth_code == 0x04 {
        // CTC Auth Failure (Length=1, p[7]: 1=no LOID, 2=bad pwd, 3=conflict)
        let fail = if p.len() >= 8 { p[7] } else { 0x01 };
        let now = tx.mono_ms();
        ctx.auth_status = match fail {
            0x01 => 2,
            0x02 => 3,
            _ => 4,
        };
        ctx.auth_status_dirty = true;
        if epon_auth_is_mac_only(ctx) {
            ctx.log_event_prio(
                LOG_WARNING,
                "oam",
                format!(
                    "CTC LOID auth failure ignored in MAC-only mode (reason={fail}: {}), keeping link active",
                    auth_meaning_str(ctx.auth_status)
                ),
                now,
            );
            return;
        }
        ctx.service_ready = false;
        ctx.backend_state = String::from("auth_failed");
        let ctrl = zte_pon_epon_ctrl {
            flags: ZTE_PON_EPON_CTRL_F_SILENCE | ZTE_PON_EPON_CTRL_F_WAN_EN,
            wan_en: 0,
            silence_sec: 60,
            ..Default::default()
        };
        let _ = tx.set_epon_ctrl(ctx, &ctrl);
        ctx.log_event_prio(
            LOG_WARNING,
            "oam",
            format!(
                "CTC LOID auth FAILURE (reason={fail}: {}), silencing 60s (auto EMAC soft-reset after expiry)",
                auth_meaning_str(ctx.auth_status)
            ),
            now,
        );
    }
}

fn handle_ctc_get<T: OamTransport>(ctx: &mut PonRuntimeState, tx: &mut T, p: &[u8]) {
    let mut resp = [0u8; 1024];
    let mut roff = 4usize;
    let mut pos = 4usize;
    let ge_ports = if ctx.cfg.ge_ports != 0 {
        ctx.cfg.ge_ports
    } else {
        4
    };

    resp[0..3].copy_from_slice(&p[0..3]);
    resp[3] = 0x02; // Extended Variable Response

    while pos + 3 <= p.len() && roff + 96 < resp.len() {
        let branch = p[pos];
        if branch == 0x00 {
            break;
        }
        let leaf = rd_be16(&p[pos + 1..pos + 3]);
        pos += 3;

        if is_obj_context(branch) {
            if pos < p.len() {
                let w = p[pos] as usize;
                if w < 0x80 && pos + 1 + w <= p.len() && roff + 4 + w < resp.len() {
                    resp[roff] = branch;
                    put_be16(&mut resp[roff + 1..roff + 3], leaf);
                    resp[roff + 3] = w as u8;
                    resp[roff + 4..roff + 4 + w].copy_from_slice(&p[pos + 1..pos + 1 + w]);
                    roff += 4 + w;
                    pos += 1 + w;
                    continue;
                }
            }
            break;
        }

        resp[roff] = branch;
        put_be16(&mut resp[roff + 1..roff + 3], leaf);
        roff += 3;

        match (branch, leaf) {
            (0xc7, 0x0001) => {
                // ONU-SN: 38B (CTC 2.x) or 54B (CTC 3.0 with 16B Extended_Model)
                let short_model = if !ctx.cfg.onu_model.is_empty() {
                    &ctx.cfg.onu_model
                } else {
                    &ctx.cfg.equipment_id
                };
                let sn_len: usize = if ctx.oam_ctc_version >= 0x30 { 54 } else { 38 };
                resp[roff] = sn_len as u8;
                roff += 1;
                pad_fixed_ascii(&mut resp[roff..roff + 4], &ctx.cfg.vendor_id);
                pad_fixed_ascii(&mut resp[roff + 4..roff + 8], short_model);
                resp[roff + 8..roff + 14].copy_from_slice(&ctx.local_mac);
                pad_fixed_ascii(&mut resp[roff + 14..roff + 22], &ctx.cfg.hw_ver);
                pad_fixed_ascii(&mut resp[roff + 22..roff + 38], &ctx.cfg.sw_ver_a);
                if sn_len == 54 {
                    pad_fixed_ascii(&mut resp[roff + 38..roff + 54], &ctx.cfg.equipment_id);
                }
                roff += sn_len;
            }
            (0xc7, 0x0002) => {
                resp[roff] = 16;
                roff += 1;
                pad_fixed_ascii(&mut resp[roff..roff + 16], &ctx.cfg.sw_ver_a);
                roff += 16;
            }
            (0xc7, 0x0003) => {
                resp[roff] = 8;
                roff += 1;
                resp[roff..roff + 8]
                    .copy_from_slice(&[b'Z', b'T', 0x27, 0x91, 0x33, 0x01, 0x20, 0x26]);
                roff += 8;
            }
            (0xc7, 0x0004) => {
                let ge_mask = if ge_ports >= 8 {
                    0xff
                } else {
                    ((1u16 << ge_ports) - 1) as u8
                };
                resp[roff] = 26;
                roff += 1;
                resp[roff..roff + 26].fill(0);
                resp[roff] = 0x01;
                resp[roff + 1] = ge_ports;
                resp[roff + 9] = ge_mask;
                resp[roff + 21] = 8;
                resp[roff + 22] = 8;
                resp[roff + 23] = 8;
                resp[roff + 24] = 8;
                resp[roff + 25] = 0;
                roff += 26;
            }
            (0xc7, 0x0005) => {
                resp[roff] = 10;
                roff += 1;
                put_be16(&mut resp[roff..roff + 2], 45 * 256);
                put_be16(&mut resp[roff + 2..roff + 4], 33000);
                put_be16(&mut resp[roff + 4..roff + 6], 6000);
                put_be16(&mut resp[roff + 6..roff + 8], 15000);
                put_be16(&mut resp[roff + 8..roff + 10], 100);
                roff += 10;
            }
            (0xc7, 0x0007) => {
                resp[roff] = 16;
                roff += 1;
                put_be32(&mut resp[roff..roff + 4], 1);
                resp[roff + 4] = 1;
                resp[roff + 5] = 0;
                resp[roff + 6] = 1;
                resp[roff + 7] = 0;
                resp[roff + 8] = 1;
                put_be32(&mut resp[roff + 9..roff + 13], 0);
                put_be16(&mut resp[roff + 13..roff + 15], ge_ports as u16);
                resp[roff + 15] = 0;
                roff += 16;
            }
            (0xc7, 0x000c) => {
                resp[roff] = 3;
                roff += 1;
                resp[roff] = 1;
                resp[roff + 1] = 0;
                resp[roff + 2] = 1;
                roff += 3;
            }
            (0x07, 0x0139) => {
                resp[roff] = 4;
                roff += 1;
                put_be32(&mut resp[roff..roff + 4], 2);
                roff += 4;
            }
            (0x07, 0x013a) => {
                let mut fec_val = 2u32;
                if let Some(ei) = tx.get_epon_info(ctx) {
                    if ei.fec_tx_en == 0 {
                        fec_val = 3;
                    }
                }
                resp[roff] = 4;
                roff += 1;
                put_be32(&mut resp[roff..roff + 4], fec_val);
                roff += 4;
            }
            _ => {
                resp[roff] = 0x86; // Attribute unsupported
                roff += 1;
            }
        }
    }
    resp[roff] = 0x00;
    roff += 1;
    send_oam_pdu(ctx, tx, 0x0050, 0xfe, &resp[..roff]);
}

fn handle_ctc_set<T: OamTransport>(ctx: &mut PonRuntimeState, tx: &mut T, p: &[u8]) {
    let mut resp = [0u8; 512];
    let mut roff = 4usize;
    let mut pos = 4usize;

    resp[0..3].copy_from_slice(&p[0..3]);
    resp[3] = 0x04; // Extended Variable Set Response

    while pos + 4 <= p.len() && roff + 16 < resp.len() {
        let branch = p[pos];
        if branch == 0x00 {
            break;
        }
        let leaf = rd_be16(&p[pos + 1..pos + 3]);
        let w = p[pos + 3] as usize;

        if is_obj_context(branch) {
            if w < 0x80 && pos + 4 + w <= p.len() && roff + 4 + w < resp.len() {
                resp[roff..roff + 4 + w].copy_from_slice(&p[pos..pos + 4 + w]);
                roff += 4 + w;
                pos += 4 + w;
                continue;
            }
            break;
        }
        if w >= 0x80 {
            pos += 4;
            continue;
        }
        if pos + 4 + w > p.len() {
            break;
        }

        if branch == 0x07 && leaf == 0x013a && w == 4 {
            let v = rd_be32(&p[pos + 4..pos + 8]);
            let en = v == 2;
            // 10G-EPON Sym RS-FEC is mandatory ON per 802.3av
            if ctx.cfg.pon_mode != ZTE_PON_MODE_10GEPON_SYM {
                let ctrl = zte_pon_epon_ctrl {
                    flags: ZTE_PON_EPON_CTRL_F_FEC_TX,
                    fec_tx: u8::from(en),
                    ..Default::default()
                };
                let _ = tx.set_epon_ctrl(ctx, &ctrl);
            }
            ctx.log_event(
                "oam",
                format!("CTC FEC mode set -> {}", if en { "enable" } else { "disable" }),
            );
        } else if branch == 0xc7 && leaf == 0x0021 && w >= 1 {
            let vmode = p[pos + 4];
            if vmode == 1 && w >= 5 {
                let vid = rd_be16(&p[pos + 7..pos + 9]) & 0x0fff;
                if (1..=4094).contains(&vid) {
                    if ctx.unicast_vids.len() < 16 {
                        ctx.unicast_vids.push(vid);
                    }
                    oam_add_flow(ctx, vid, vid, ZTE_PON_VLAN_PASS);
                }
            } else if vmode == 2 && w >= 9 {
                let mut p_off = pos + 9;
                while p_off + 8 <= pos + 4 + w {
                    let u_vid = rd_be16(&p[p_off + 2..p_off + 4]) & 0x0fff;
                    let a_vid = rd_be16(&p[p_off + 6..p_off + 8]) & 0x0fff;
                    if (1..=4094).contains(&u_vid) && (1..=4094).contains(&a_vid) {
                        let act = if u_vid == a_vid {
                            ZTE_PON_VLAN_PASS
                        } else {
                            ZTE_PON_VLAN_TRANSLATE
                        };
                        oam_add_flow(ctx, u_vid, a_vid, act);
                    }
                    p_off += 8;
                }
            } else if vmode == 4 && w >= 5 {
                let mut p_off = pos + 9;
                while p_off + 4 <= pos + 4 + w {
                    let vid = rd_be16(&p[p_off + 2..p_off + 4]) & 0x0fff;
                    if (1..=4094).contains(&vid) {
                        oam_add_flow(ctx, vid, vid, ZTE_PON_VLAN_PASS);
                    }
                    p_off += 4;
                }
            }
            if ctx.cfg.loid.is_empty() || ctx.auth_status == -1 {
                epon_maybe_mark_service_ready(ctx, tx, "ctc_vlan");
            }
            ctx.datapath_dirty = true;
            ctx.datapath_due_ms = tx.mono_ms().saturating_add(100);
        }

        resp[roff] = branch;
        put_be16(&mut resp[roff + 1..roff + 3], leaf);
        resp[roff + 3] = 0x80; // Set_OK
        roff += 4;
        pos += 4 + w;
    }

    resp[roff] = 0x00;
    roff += 1;
    send_oam_pdu(ctx, tx, 0x0050, 0xfe, &resp[..roff]);
}

pub(crate) fn handle_ctc_ext_oam<T: OamTransport>(
    ctx: &mut PonRuntimeState,
    tx: &mut T,
    p: &[u8],
) {
    if p.len() < 4 {
        return;
    }
    match p[3] {
        0x09 => handle_ctc_churning(ctx, tx, p),
        0x05 => handle_ctc_auth(ctx, tx, p),
        0x01 => handle_ctc_get(ctx, tx, p),
        0x03 => handle_ctc_set(ctx, tx, p),
        _ => {}
    }
}
