// SPDX-License-Identifier: GPL-2.0-only
//! Shared ZX279201 Silicon Fabric Layer (Stage A / Stage B / Stage E).
//!
//! Handles chip identification (`0x00004c >> 16 == 0x201d`), PON-family clock gating
//! (`0x030074`), mode muxing (`0x03004a`), PUB / MOPC / XMAC1 Bridge initialization,
//! MAC hardware/soft resets, and URSM upstream GEM/LLID routing (`rsm_des_0/1`).

use crate::bus::Zx279201Bus;
use crate::hal::{GemRoute, OltError, PonFamily, Result};
use crate::regs::{self, greg, pub_fabric, top, RsmDesEntry};

/// Hardware identity and boot status probed from ZX279201 top registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChipProbeInfo {
    pub raw_chip_id: u32,
    pub chip_id: u16,
    pub version_data: u32,
    pub init_sta: u32,
    pub serdes_rst_state: u32,
    pub optical_state: u32,
}

impl ChipProbeInfo {
    /// Returns `true` when optical module is seated (`pon_absent[0] == 0`) with no fault (`bit 1 == 0`).
    #[inline]
    pub const fn optical_ready(&self) -> bool {
        (self.optical_state & 0x3) == 0
    }
}

/// Probes ZX279201 silicon via `0x00004c` and verifies `(raw >> 16) == 0x201d`.
pub fn probe_chip(bus: &dyn Zx279201Bus) -> Result<ChipProbeInfo> {
    let raw_chip_id = bus.read32(top::REG_CHIP_ID)?;
    let chip_id = (raw_chip_id >> 16) as u16;
    if chip_id != top::CHIP_ID_ZX279201 {
        return Err(OltError::Bus(format!(
            "未检测到兼容的光接入芯片: 读取 ID=0x{chip_id:04x} (原始值 0x{raw_chip_id:08x})，期望 0x{:04x}",
            top::CHIP_ID_ZX279201
        )));
    }
    let version_data = bus.read32(top::REG_VERSION_DATA)?;
    let init_sta = bus.read32(top::REG_INIT_STA)?;
    let serdes_rst_state = bus.read32(top::REG_SERDES_RST_STATE)?;
    let optical_state = bus.read32(top::REG_OPTICAL_STATE)?;
    Ok(ChipProbeInfo {
        raw_chip_id,
        chip_id,
        version_data,
        init_sta,
        serdes_rst_state,
        optical_state,
    })
}

/// Validates PON port index (`0..=15`).
#[inline]
pub fn validate_pon_port(pon: u8) -> Result<()> {
    if pon > regs::MAX_PON_PORT {
        return Err(OltError::InvalidArg(format!(
            "PON 端口编号 {pon} 超出硬件范围 (0..={})",
            regs::MAX_PON_PORT
        )));
    }
    Ok(())
}

/// Stage A — Early chip, MOPC EPON filter, XMAC1 bridge FIFOs, PON clock gate & mode mux.
///
/// Mirrors verified `fpp_dev_init` (`0x00014c98`) while adapting `0x04032e`, `0x030074`,
/// and `0x03004a` cleanly to any [`PonFamily`].
pub fn init_stage_a(bus: &dyn Zx279201Bus, pon: u8, family: PonFamily) -> Result<()> {
    validate_pon_port(pon)?;

    // 1. MOPC EPON filter (`0x04032e`): disabled (`0x7`) for GPON/XG(S)-PON, enabled (`0x0`) for EPON.
    let epon_filter_val = if family.is_epon() {
        pub_fabric::MOPC_FILTER_EPON_ENABLE
    } else {
        pub_fabric::MOPC_FILTER_EPON_DISABLE
    };
    bus.write32(regs::ursm_reg(pub_fabric::MOPC_FILTER_EPON_EN_CFG, pon), epon_filter_val)?;

    // 2. XMAC1 Bridge FIFO & framing defaults (global `0x050009..0x050011`).
    bus.write32(pub_fabric::BRIDGE_CFG_11, 0x0000_0004)?;
    bus.write32(pub_fabric::BRIDGE_CFG_09, 0x0000_01ff)?;
    bus.write32(pub_fabric::BRIDGE_CFG_0A, 0x0000_0001)?;
    bus.write32(pub_fabric::BRIDGE_CFG_0B, 0x0000_0001)?;
    bus.write32(pub_fabric::BRIDGE_CFG_0C, 0x0000_0001)?;
    bus.write32(pub_fabric::BRIDGE_CFG_0D, 0x0000_0003)?;
    bus.write32(pub_fabric::BRIDGE_CFG_0E, 0x0000_0001)?;

    // 3. Global PON clock gating (`0x030003`, `0x030074`).
    bus.write32(regs::pon_reg(greg::CHIP_TEST_CFG, pon), 0x0000_0001)?;
    bus.write32(
        regs::pon_reg(greg::PONMAC_CLK_GATING_CTRL, pon),
        family.clock_gate_reg_val(),
    )?;

    // 4. Mode mux (`0x03004a` `xgpon_sel` + EPON/XEPON mode selectors when in EPON mode).
    match family {
        PonFamily::Gpon => {
            bus.write32(
                regs::pon_reg(greg::XGPON_SEL, pon),
                greg::XGPON_SEL_GPON_DEFAULT & !greg::XGPON_SEL_GPON_SYM_SEL,
            )?;
            bus.write32(regs::pon_reg(greg::EPON_GPON_CFG, pon), 1)?;
        }
        PonFamily::GponSym => {
            bus.write32(
                regs::pon_reg(greg::XGPON_SEL, pon),
                greg::XGPON_SEL_GPON_DEFAULT,
            )?;
            bus.write32(regs::pon_reg(greg::EPON_GPON_CFG, pon), 1)?;
        }
        PonFamily::XgPon | PonFamily::XgsPon => {
            bus.write32(
                regs::pon_reg(greg::XGPON_SEL, pon),
                greg::XGPON_SEL_XGPON_DEFAULT | greg::XGPON_SEL_PONMAC_RX_EN,
            )?;
            bus.write32(regs::pon_reg(greg::EPON_GPON_CFG, pon), 1)?;
        }
        PonFamily::Epon1G => {
            bus.write32(regs::pon_reg(greg::EPON_GPON_CFG, pon), 0)?;
            bus.write32(regs::pon_reg(greg::XGPON_SEL, pon), greg::XGPON_SEL_BIT_ORDER_EN)?;
        }
        PonFamily::Epon10G => {
            bus.write32(regs::pon_reg(greg::EPON_GPON_CFG, pon), 0)?;
            bus.write32(regs::pon_reg(greg::XEPON_PON_SEL, pon), 0x0000_0002)?;
            bus.write32(
                regs::pon_reg(greg::XGPON_SEL, pon),
                greg::XGPON_SEL_BIT_ORDER_EN | greg::XGPON_SEL_PONMAC_RX_EN,
            )?;
        }
    }

    Ok(())
}

/// Pulses a PON family's hardware reset and soft reset registers (`1` -> `0`).
pub fn pulse_mac_reset(bus: &dyn Zx279201Bus, pon: u8, family: PonFamily) -> Result<()> {
    let (hw_rst, soft_rst) = match family {
        PonFamily::Gpon | PonFamily::GponSym => (greg::GPON_GLRST_HW, greg::GPON_GLRST_SOFT),
        PonFamily::XgPon | PonFamily::XgsPon => (greg::XGPON_GLRST_HW, greg::XGPON_GLRST_SOFT),
        PonFamily::Epon1G => (greg::EPON_GLRST_HW, greg::EPON_GLRST_SOFT),
        PonFamily::Epon10G => (greg::XEPON_GLRST_HW, greg::XEPON_GLRST_SOFT),
    };
    let hw_addr = regs::pon_reg(hw_rst, pon);
    let soft_addr = regs::pon_reg(soft_rst, pon);

    bus.write32(hw_addr, 1)?;
    bus.write32(hw_addr, 0)?;
    bus.write32(soft_addr, 1)?;
    bus.write32(soft_addr, 0)?;
    Ok(())
}

/// Stage B — PUB clock gates/banks readiness, family MAC reset, MOPC enable, XMAC1 & URSM sizing.
pub fn init_stage_b(bus: &dyn Zx279201Bus, pon: u8, family: PonFamily) -> Result<()> {
    validate_pon_port(pon)?;

    // 1. Ensure PUB MMCT/MPMG & URSM clock gates are enabled.
    bus.write32(regs::ursm_reg(pub_fabric::PUB_MMCT_MPMG_CLK_GATE_EN, pon), 1)?;
    bus.write32(regs::ursm_reg(pub_fabric::PUB_URSM_CLK_GATE_EN, pon), 1)?;

    // Verify silicon PUB bank initialization completed (MMCT/MPMG banks auto-configured in FPP silicon).
    let pub_done = bus.read32(regs::ursm_reg(pub_fabric::PUB_INIT_DONE, pon))?;
    if (pub_done & 1) == 0 {
        // Trigger soft reset release if PUB IRAM wasn't ready yet.
        bus.write32(regs::ursm_reg(pub_fabric::PUB_IRAM_SOFT_RSTB, pon), 1)?;
    }

    // 2. Family-specific MAC HW + soft reset.
    pulse_mac_reset(bus, pon, family)?;

    // 3. Enable MOPC datapath (`0x040313 = 1`).
    bus.write32(regs::ursm_reg(pub_fabric::MOPC_EN, pon), 1)?;

    // 4. Configure XMAC1 short-frame thresholds & inner-port error mask (`0x050023`, `0x050036`, `0x0b0035`).
    bus.write32(pub_fabric::BRIDGE_XMAC1_TX_SHORT_BYTENUM, 60)?;
    bus.write32(pub_fabric::BRIDGE_XMAC1_RX_SHORT_BYTENUM, 60)?;
    bus.write32(top::REG_XMAC_ERR_MASK1, 0x0000_0000)?;

    // 5. Clear & unmask top-level PON IRQ mask (`0x000003`).
    bus.write32(top::REG_PON_IRQ_MASK, 0x0000_0000)?;

    // 6. Configure URSM frame length bounds (port 0 for GPON/EPON, port 1 for XG/XGS-PON).
    let (cfg_len_reg, omcfg_reg) = if family.is_xgpon() {
        (pub_fabric::URSM_RSM_CFG_LEN_1, pub_fabric::URSM_OMCFG_1)
    } else {
        (pub_fabric::URSM_RSM_CFG_LEN_0, pub_fabric::URSM_OMCFG_0)
    };
    bus.write32(
        regs::ursm_reg(cfg_len_reg, pon),
        pub_fabric::URSM_CFG_LEN_DEFAULT,
    )?;
    bus.write32(
        regs::ursm_reg(omcfg_reg, pon),
        pub_fabric::URSM_OMCFG_DEFAULT,
    )?;

    Ok(())
}

/// Stage E — Enables URSM reassembly engine (`rsmcon_0` for GPON/EPON, `rsmcon_1` for XG/XGS-PON).
pub fn init_stage_e_ursm_enable(bus: &dyn Zx279201Bus, pon: u8, family: PonFamily) -> Result<()> {
    validate_pon_port(pon)?;
    let rsmcon = if family.is_xgpon() {
        pub_fabric::URSM_RSMCON_1
    } else {
        pub_fabric::URSM_RSMCON_0
    };
    bus.write32(
        regs::ursm_reg(rsmcon, pon),
        pub_fabric::URSM_RSMCON_ENABLE,
    )
}

/// Programs a single GEM Port-ID (or EPON LLID) upstream destination into URSM `rsm_des_0/1`.
///
/// - `0..2048` -> `rsm_des_0` (`mem_id = 0x001`)
/// - `2048..4096` -> `rsm_des_1` (`mem_id = 0x011`)
/// - `GemRoute::Drop = 0`, `GemRoute::EthData = 1` (`fttr0` `0x0702`), `GemRoute::Omci = 2` (`mini-olt` `0x0701`).
pub fn set_ursm_gem_route(
    bus: &dyn Zx279201Bus,
    pon: u8,
    gem_id: u16,
    route: GemRoute,
) -> Result<()> {
    validate_pon_port(pon)?;
    let (mem_id, idx) = RsmDesEntry::target_for_gem(gem_id).ok_or_else(|| {
        OltError::InvalidArg(format!("GEM 端口编号超出硬件范围 (0..=4095): {gem_id}"))
    })?;
    let entry = RsmDesEntry { route };
    bus.ursm_indir_write(pon, mem_id, idx, entry.encode())
}

/// Reads back a GEM Port-ID's upstream route from URSM `rsm_des_0/1` (using PUB bit-29 read).
pub fn get_ursm_gem_route(bus: &dyn Zx279201Bus, pon: u8, gem_id: u16) -> Result<GemRoute> {
    validate_pon_port(pon)?;
    let (mem_id, idx) = RsmDesEntry::target_for_gem(gem_id).ok_or_else(|| {
        OltError::InvalidArg(format!("GEM 端口编号超出硬件范围 (0..=4095): {gem_id}"))
    })?;
    let raw = bus.ursm_indir_read(pon, mem_id, idx)?;
    Ok(RsmDesEntry::decode(raw).route)
}

/// Clears a contiguous range of URSM `rsm_des_0/1` entries to [`GemRoute::Drop`].
pub fn clear_ursm_gem_routes(bus: &dyn Zx279201Bus, pon: u8, start_gem: u16, count: u16) -> Result<()> {
    validate_pon_port(pon)?;
    let end = start_gem.saturating_add(count).min(4096);
    for gem in start_gem..end {
        set_ursm_gem_route(bus, pon, gem, GemRoute::Drop)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::{BusOp, InMemoryBus};

    #[test]
    fn probe_chip_detects_zx279201_and_rejects_mismatch() {
        let bus = InMemoryBus::new_zx279201();
        let info = probe_chip(&bus).unwrap();
        assert_eq!(info.chip_id, 0x201d);
        assert!(info.optical_ready());

        bus.seed_reg(top::REG_CHIP_ID, 0xffff_ffff);
        assert!(probe_chip(&bus).is_err());
    }

    #[test]
    fn stage_a_b_e_register_sequence_across_families() {
        for family in [
            PonFamily::Gpon,
            PonFamily::GponSym,
            PonFamily::XgPon,
            PonFamily::XgsPon,
            PonFamily::Epon1G,
            PonFamily::Epon10G,
        ] {
            let bus = InMemoryBus::new_zx279201();
            init_stage_a(&bus, 0, family).unwrap();
            init_stage_b(&bus, 0, family).unwrap();
            init_stage_e_ursm_enable(&bus, 0, family).unwrap();

            assert_eq!(
                bus.peek_reg(greg::PONMAC_CLK_GATING_CTRL),
                family.clock_gate_reg_val()
            );
            assert_eq!(bus.peek_reg(pub_fabric::MOPC_EN), 1);
            let expected_filter = if family.is_epon() {
                pub_fabric::MOPC_FILTER_EPON_ENABLE
            } else {
                pub_fabric::MOPC_FILTER_EPON_DISABLE
            };
            assert_eq!(
                bus.peek_reg(pub_fabric::MOPC_FILTER_EPON_EN_CFG),
                expected_filter
            );

            let rsmcon = if family.is_xgpon() {
                pub_fabric::URSM_RSMCON_1
            } else {
                pub_fabric::URSM_RSMCON_0
            };
            assert_eq!(bus.peek_reg(rsmcon), pub_fabric::URSM_RSMCON_ENABLE);

            // Ensure Stage A bridge writes executed
            let ops = bus.ops();
            assert!(ops.contains(&BusOp::Write {
                addr: pub_fabric::BRIDGE_CFG_11,
                val: 4
            }));
            assert!(ops.contains(&BusOp::Write {
                addr: pub_fabric::BRIDGE_CFG_09,
                val: 0x1ff
            }));
        }
    }

    #[test]
    fn ursm_gem_routing_handles_low_and_high_banks() {
        let bus = InMemoryBus::new_zx279201();
        set_ursm_gem_route(&bus, 0, 1, GemRoute::Omci).unwrap();
        set_ursm_gem_route(&bus, 0, 256, GemRoute::EthData).unwrap();
        set_ursm_gem_route(&bus, 0, 2048, GemRoute::EthData).unwrap();
        set_ursm_gem_route(&bus, 0, 4095, GemRoute::Omci).unwrap();

        assert_eq!(get_ursm_gem_route(&bus, 0, 1).unwrap(), GemRoute::Omci);
        assert_eq!(get_ursm_gem_route(&bus, 0, 256).unwrap(), GemRoute::EthData);
        assert_eq!(get_ursm_gem_route(&bus, 0, 2048).unwrap(), GemRoute::EthData);
        assert_eq!(get_ursm_gem_route(&bus, 0, 4095).unwrap(), GemRoute::Omci);

        set_ursm_gem_route(&bus, 0, 2048, GemRoute::Drop).unwrap();
        assert_eq!(get_ursm_gem_route(&bus, 0, 2048).unwrap(), GemRoute::Drop);
        assert!(set_ursm_gem_route(&bus, 0, 4096, GemRoute::EthData).is_err());
    }
}
