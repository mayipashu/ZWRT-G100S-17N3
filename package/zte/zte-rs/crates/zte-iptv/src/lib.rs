// SPDX-License-Identifier: GPL-2.0-only
//! ZTE Dedicated IPTV Suite (`zte-iptv`):
//! - `main_zte_iptv_omcproxy`: Pure-fw4 IGMPv1/v2/v3 & RFC 3810 MLDv1/v2 multicast proxy
//! - `main_zte_iptv_msd`: High-performance epoll Multicast / FCC / RTSP -> HTTP unicast hub
//! - `main_zte_iptv_ctl`: LuCI IPTV channel/bridge/daemon orchestrator & RFC 8259 status API

pub mod ctl;
pub mod msd;
pub mod net_ffi;
pub mod omcproxy;

#[cfg(test)]
mod tests;

pub use ctl::main_zte_iptv_ctl;
pub use msd::main_zte_iptv_msd;
pub use omcproxy::main_zte_iptv_omcproxy;
