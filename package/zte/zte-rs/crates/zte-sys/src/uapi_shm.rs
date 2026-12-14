// SPDX-License-Identifier: GPL-2.0-only
//! Exact ABI bindings for zte_pon_shm.h (SeqLock mmap shared telemetry page v4).

#![allow(non_camel_case_types, dead_code)]

use std::sync::atomic::{fence, AtomicU32, Ordering};

pub const ZTE_PON_SHM_MAGIC: u32 = 0x5a50_4f4e; // "ZPON"
pub const ZTE_PON_SHM_VERSION: u32 = 4;
pub const ZTE_PON_SHM_PATH: &str = "/var/run/zte-pon.shm";

pub const ZTE_PON_SHM_HIST_LEN: usize = 60;
pub const ZTE_PON_SHM_MAX_PORTS: usize = 6;
pub const ZTE_PON_SHM_MAX_VLANS: usize = 8;
pub const ZTE_PON_SHM_MAX_FLOWS: usize = 16;
pub const ZTE_PON_SHM_MAX_L2BR: usize = 4;
pub const ZTE_PON_SHM_DBM_INVALID: i16 = -32768;

pub const ZTE_EPON_FEC_VALID: u8 = 0x80;
pub const ZTE_EPON_FEC_RX: u8 = 0x01;
pub const ZTE_EPON_FEC_TX: u8 = 0x02;

pub const ZTE_ZX201_READY_VALID: u16 = 0x01;
pub const ZTE_ZX201_CPU_VALID: u16 = 0x02;
pub const ZTE_ZX201_PHY_VALID: u16 = 0x04;
pub const ZTE_ZX201_XMAC3_VALID: u16 = 0x08;
pub const ZTE_ZX201_XMAC3_UP: u16 = 0x10;
pub const ZTE_ZX201_SPI_LINKS: u16 = 0x20;
pub const ZTE_ZX201_LAN1_INDEX: usize = 1;

pub const ZTE_FTTR_COUNTS_VALID: u16 = 0x0001;
pub const ZTE_FTTR_TX_VALID: u16 = 0x0002;
pub const ZTE_FTTR_SERDES_VALID: u16 = 0x0004;
pub const ZTE_FTTR_ENABLED: u16 = 0x0008;
pub const ZTE_FTTR_PLL_LOCKED: u16 = 0x0010;
pub const ZTE_FTTR_RX_LOS: u16 = 0x0020;
pub const ZTE_FTTR_CDR_LOCKED: u16 = 0x0040;
pub const ZTE_FTTR_GPON_VALID: u16 = 0x0080;
pub const ZTE_FTTR_URXR_DONE: u16 = 0x0100;
pub const ZTE_FTTR_UDBR_DONE: u16 = 0x0200;
pub const ZTE_FTTR_READY_VALID: u16 = 0x0400;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct zte_pon_shm_port {
    pub name: [u8; 8],
    pub cap: [u8; 12],
    pub duplex: [u8; 12],
    pub operstate: [u8; 12],
    pub present: u8,
    pub up: u8,
    pub pad0: u16,
    pub speed_mbps: i32,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_bps: u64,
    pub tx_bps: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct zte_pon_shm_vlan {
    pub name: [u8; 24],
    pub operstate: [u8; 12],
    pub present: u8,
    pub carrier: u8,
    pub vid: u16,
    pub rx_packets: u64,
    pub rx_bytes: u64,
    pub tx_packets: u64,
    pub tx_bytes: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct zte_pon_shm_flow {
    pub alloc_id: u16,
    pub gem_id: u16,
    pub uni_vid: u16,
    pub ani_vid: u16,
    pub vlan_act: u8,
    pub pbit_mask: u8,
    pub multicast: u8,
    pub aes_enable: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct zte_pon_shm_l2br_slot {
    pub active: u8,
    pub vlan_filtered: u8,
    pub vlan_act: u8,
    pub pon_pcp: u8,
    pub uni_vid: u16,
    pub wire_vid: u16,
    pub mcast_vid: u16,
    pub lan_vid: u16,
    pub gem_id: u16,
    pub usch_qid: u16,
    pub fdb_learned: u16,
    pub fdb_hw_active: u16,
    pub rx_pkts: u32,
    pub tx_pkts: u32,
    pub bridge: [u8; 16],
    pub pon_ifname: [u8; 16],
    pub mcast_ifname: [u8; 16],
    pub lan_ports: [u8; 48],
}

impl Default for zte_pon_shm_l2br_slot {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct zte_pon_shm {
    pub seq: u32,
    pub magic: u32,
    pub version: u32,
    pub static_gen: u32,
    pub mono_ms: u64,
    pub last_viewer_ms: u64,
    pub sample_interval_ms: u32,
    pub pid: u32,

    pub drv_present: u8,
    pub pon_mode_id: u8,
    pub onu_state_num: u8,
    pub initialized: u8,
    pub tx_enabled: u8,
    pub rx_los: u8,
    pub bosa_opsd: u8,
    pub pll_locked: u8,
    pub cdr_locked: u8,
    pub ds_synced: u8,
    pub keys_derived: u8,
    pub omci_mic_verified: u8,
    pub service_ready: u8,
    pub regid_set: u8,
    pub loid_auth_status: u8,
    pub omci_tx_mode: u8,
    pub omci_ik_mode: u8,
    pub epon_fec_flags: u8,
    pub onu_id: u16,
    pub eqd: u32,
    pub drv_flow_count: u32,
    pub ploam_rx_cnt: u32,
    pub ploam_tx_cnt: u32,
    pub omci_rx_cnt: u32,
    pub omci_tx_cnt: u32,
    pub omci_fifo_recoveries: u32,
    pub deactivate_cnt: u32,
    pub disable_sn_cnt: u32,
    pub o5_stall_recoveries: u32,
    pub ugem_omcc_tx_pkts: u32,
    pub irq_cnt: u64,
    pub mode_str: [u8; 16],
    pub onu_state_str: [u8; 28],
    pub onu_id_str: [u8; 20],
    pub pon_netdev: [u8; 16],
    pub active_sn: [u8; 20],
    pub active_loid: [u8; 28],
    pub pon_tag_hex: [u8; 20],
    pub serdes_seq: [u8; 24],
    pub init_stage: [u8; 20],

    pub pond_channel_avail: u8,
    pub pond_loid_cfg: u8,
    pub pond_enh_sec: u8,
    pub pond_enh_state: u8,
    pub pond_msk_active: u8,
    pub pond_omcc_ver: u8,
    pub pond_auth_status: i16,
    pub active_alloc_id: u16,
    pub active_gem_id: u16,
    pub mib_count: u16,
    pub tcont_count: u16,
    pub gem_port_count: u16,
    pub vlan_rule_count: u16,
    pub vlan_id_cnt: u8,
    pub mcast_vid_cnt: u8,
    pub vlan_ids: [u16; 16],
    pub mcast_vids: [u16; 16],
    pub pond_rx_msgs: u64,
    pub pond_tx_msgs: u64,
    pub pond_parse_errs: u64,
    pub pond_version: [u8; 16],
    pub pond_protocol: [u8; 8],
    pub pond_state: [u8; 24],
    pub pond_auth_meaning: [u8; 24],
    pub pond_enh_mode: [u8; 12],
    pub olt_vendor_id: [u8; 8],
    pub olt_equip_id: [u8; 24],
    pub olt_version: [u8; 18],

    pub fac_has_loid_pw: u8,
    pub fac_has_regid: u8,
    pub pad_fac: u16,
    pub fac_param_part: [u8; 16],
    pub fac_model: [u8; 48],
    pub fac_hw_ver: [u8; 20],
    pub fac_sn: [u8; 20],
    pub fac_vendor_id: [u8; 8],
    pub fac_vssn: [u8; 16],
    pub fac_mac: [u8; 20],
    pub fac_loid: [u8; 28],

    pub opt_valid_ddm: u8,
    pub opt_calib_busy: u8,
    pub opt_ring_head: u16,
    pub opt_ring_count: u16,
    pub pad_opt: u16,
    pub opt_calib_bytes: u32,
    pub opt_temp_x100: i32,
    pub opt_vcc_mv: i32,
    pub opt_bias_ua10: i32,
    pub opt_tx_dbm_x100: i32,
    pub opt_rx_dbm_x100: i32,
    pub rx_dbm_ring: [i16; ZTE_PON_SHM_HIST_LEN],
    pub tx_dbm_ring: [i16; ZTE_PON_SHM_HIST_LEN],
    pub opt_i2c_bus: [u8; 12],
    pub opt_chip: [u8; 16],
    pub opt_calib_part: [u8; 16],
    pub opt_calib_status: [u8; 24],
    pub opt_a2_status: [u8; 16],

    pub fttr_present: u8,
    pub fttr_zx201_ready: u8,
    pub fttr_pon_abs: u8,
    pub fttr_bob_rst_n: u8,
    pub fttr_tx_disable: u8,
    pub fttr_ctrl_en: u8,
    pub fttr_bosa_present: u8,
    pub fttr_bosa_calibrated: u8,
    pub fttr_bosa_valid_ddm: u8,
    pub fttr_bosa_bus: u8,
    pub fttr_bosa_addr: u16,
    pub fttr_zx201_chip_id: u32,
    pub fttr_die_temp_raw: u32,
    pub fttr_onu_online: u32,
    pub fttr_onu_total: u32,
    pub fttr_temp_x100: i32,
    pub fttr_vcc_mv: i32,
    pub fttr_bias_ua10: i32,
    pub fttr_tx_dbm_x100: i32,
    pub fttr_rx_dbm_x100: i32,
    pub fttr_raw_ddm: [u8; 10],
    pub fttr_flags: u16,
    pub fttr_mode: [u8; 24],
    pub fttr_phase: [u8; 24],
    pub fttr_bosa_chip: [u8; 16],
    pub fttr_calib_part: [u8; 24],

    pub npu_flow_offload: u8,
    pub npu_flow_offload_hw: u8,
    pub npu_fullcone: u8,
    pub npu_fullcone_active: u8,
    pub npu_ready: u8,
    pub npu_qos_enabled: u8,
    pub npu_l2br_armed: u8,
    pub npu_zx201_ready: u8,
    pub npu_zx201_10g_link: u8,
    pub npu_zx201_phy_link: u8,
    pub npu_api: u16,
    pub npu_seddr_mb: u32,
    pub npu_ddr_mb: u32,
    pub npu_zcam_used: u32,
    pub npu_conntrack_total: u32,
    pub npu_conntrack_offload: u32,
    pub npu_tcp_cc: [u8; 16],
    pub npu_wan_ports: [u8; 32],
    pub npu_zx201_id: [u8; 16],

    pub sys_cpu_cur_khz: u32,
    pub sys_cpu_max_khz: u32,
    pub sys_temp_cpu_x10: i32,
    pub sys_temp_wifi24_x10: i32,
    pub sys_temp_wifi5_x10: i32,
    pub sys_mem_total_kb: u32,
    pub sys_mem_used_kb: u32,
    pub sys_mem_avail_kb: u32,
    pub sys_zram_total_kb: u32,
    pub sys_zram_used_kb: u32,
    pub sys_uptime_sec: u32,
    pub sys_cpu_gov: [u8; 20],
    pub sys_load1: [u8; 12],

    pub port_count: u8,
    pub vlan_count: u8,
    pub flow_count: u8,
    pub l2br_supported: u8,
    pub l2br_ppu_armed: u8,
    pub l2br_slot_count: u8,
    pub l2br_fdb_hw: u16,
    pub l2br_fdb_used: u16,
    pub npu_zx201_flags: u16,
    pub l2br_pon_rx_pkts: u32,
    pub l2br_pon_tx_pkts: u32,
    pub ports: [zte_pon_shm_port; ZTE_PON_SHM_MAX_PORTS],
    pub vlans: [zte_pon_shm_vlan; ZTE_PON_SHM_MAX_VLANS],
    pub flows: [zte_pon_shm_flow; ZTE_PON_SHM_MAX_FLOWS],
    pub l2br_slots: [zte_pon_shm_l2br_slot; ZTE_PON_SHM_MAX_L2BR],
}

impl Default for zte_pon_shm {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

/// Lock-free SeqLock write begin (exact C11 memory ordering parity).
pub unsafe fn shm_write_begin(shm: *mut zte_pon_shm) {
    let seq_ptr = &(*shm).seq as *const u32 as *const AtomicU32;
    let s = (*seq_ptr).load(Ordering::Relaxed);
    (*seq_ptr).store((s.wrapping_add(1)) | 1, Ordering::Release);
    fence(Ordering::AcqRel);
}

/// Lock-free SeqLock write end.
pub unsafe fn shm_write_end(shm: *mut zte_pon_shm) {
    let seq_ptr = &(*shm).seq as *const u32 as *const AtomicU32;
    let s = (*seq_ptr).load(Ordering::Relaxed);
    fence(Ordering::Release);
    (*seq_ptr).store((s.wrapping_add(1)) & !1, Ordering::Release);
}

/// Lock-free SeqLock reader snapshot (up to 12 retries).
pub unsafe fn shm_read_snapshot(shm: *const zte_pon_shm) -> Option<zte_pon_shm> {
    if shm.is_null() {
        return None;
    }
    let seq_ptr = &(*shm).seq as *const u32 as *const AtomicU32;
    for _ in 0..12 {
        let s1 = (*seq_ptr).load(Ordering::Acquire);
        if (s1 & 1) != 0 {
            continue;
        }
        let mut out = zte_pon_shm::default();
        std::ptr::copy_nonoverlapping(shm as *const u8, &mut out as *mut zte_pon_shm as *mut u8, std::mem::size_of::<zte_pon_shm>());
        fence(Ordering::Acquire);
        let s2 = (*seq_ptr).load(Ordering::Acquire);
        if s1 == s2 && out.magic == ZTE_PON_SHM_MAGIC && out.version == ZTE_PON_SHM_VERSION {
            out.seq = s1;
            return Some(out);
        }
    }
    None
}
