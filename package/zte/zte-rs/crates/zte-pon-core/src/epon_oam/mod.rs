// SPDX-License-Identifier: GPL-2.0-only
//! IEEE 802.3ah OAM Discovery + CTC 2.0/2.1/3.0 Extended OAM + LOID Authentication +
//! Triple Churning key exchange engine (100% parity with `epon_oam.c` & Issue #7 G100P-17N6 fixes).
//!
//! Architecture:
//! - [`proto`] — pure IEEE 802.3ah discovery, OAMPDU framing, periodic timers, and [`OamTransport`] trait
//! - [`ctc`] — pure CTC 2.0/2.1/3.0 Extended OAM handlers (`0x01` Get, `0x03` Set, `0x05` Auth, `0x09` Churning)
//! - [`transport`] — Linux `/dev/zte-pon` + `AF_PACKET` (`ETH_P_SLOW`) socket & ioctl adapter

pub mod ctc;
pub mod proto;
pub mod transport;

pub use proto::{
    build_info_pdu_body, build_oam_frame, epon_auth_is_mac_only, epon_auth_skip_loid,
    oam_periodic_with, oam_process_frame_with, oam_profile_is_ieee_only, oam_reset_state,
    OamTransport, OAM_ETHERTYPE_HI, OAM_ETHERTYPE_LO, OAM_SUBTYPE, SLOW_PROTO_MAC,
};
pub use transport::{
    oam_close_socket, oam_handle_rx, oam_open_socket, oam_periodic, oam_process_frame,
    LinuxOamTransport,
};
