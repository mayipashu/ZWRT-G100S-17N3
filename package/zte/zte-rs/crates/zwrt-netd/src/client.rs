// SPDX-License-Identifier: GPL-2.0-only
//! Pure-Rust DHCPv4 client state machine (RFC 2131), DHCPv6 Solicit codec (RFC 8415),
//! and PPPoE discovery/supervisor (`PADI`/`PADO`/`PADR`/`PADS`/`PADT` + `pppd` launcher).

#![allow(dead_code)]

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::os::raw::{c_int, c_void};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use zte_sys::libc_ffi::{
    bind, close, ifname_to_index, monotonic_ms, recvfrom, sendto, setsockopt, socket, sockaddr_ll,
    socklen_t, timeval, AF_PACKET, SOCK_CLOEXEC, SOCK_RAW, SOL_SOCKET, SO_RCVTIMEO,
};

// ============================================================================
// RFC 2131 DHCPv4 Packet Codec & Client State Machine
// ============================================================================

pub const DHCP_MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];
pub const BOOTREQUEST: u8 = 1;
pub const BOOTREPLY: u8 = 2;
pub const HTYPE_ETHERNET: u8 = 1;
pub const HLEN_ETHERNET: u8 = 6;
pub const DHCP_FLAG_BROADCAST: u16 = 0x8000;

pub const DHCPDISCOVER: u8 = 1;
pub const DHCPOFFER: u8 = 2;
pub const DHCPREQUEST: u8 = 3;
pub const DHCPDECLINE: u8 = 4;
pub const DHCPACK: u8 = 5;
pub const DHCPNAK: u8 = 6;
pub const DHCPRELEASE: u8 = 7;
pub const DHCPINFORM: u8 = 8;

pub const OPT_SUBNET_MASK: u8 = 1;
pub const OPT_ROUTER: u8 = 3;
pub const OPT_DNS: u8 = 6;
pub const OPT_HOSTNAME: u8 = 12;
pub const OPT_DOMAIN_NAME: u8 = 15;
pub const OPT_MTU: u8 = 26;
pub const OPT_REQUESTED_IP: u8 = 50;
pub const OPT_LEASE_TIME: u8 = 51;
pub const OPT_MSG_TYPE: u8 = 53;
pub const OPT_SERVER_ID: u8 = 54;
pub const OPT_PARAM_REQ_LIST: u8 = 55;
pub const OPT_T1_RENEWAL: u8 = 58;
pub const OPT_T2_REBINDING: u8 = 59;
pub const OPT_CLIENT_ID: u8 = 61;
pub const OPT_END: u8 = 255;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DhcpLease {
    pub ip: Ipv4Addr,
    pub subnet_mask: Ipv4Addr,
    pub router: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub domain: Option<String>,
    pub mtu: Option<u16>,
    pub server_id: Ipv4Addr,
    pub lease_secs: u32,
    pub t1_secs: u32,
    pub t2_secs: u32,
    pub acquired_ms: u64,
}

impl DhcpLease {
    pub fn prefix_len(&self) -> u8 {
        u32::from(self.subnet_mask).count_ones() as u8
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DhcpV4Message {
    pub op: u8,
    pub xid: u32,
    pub secs: u16,
    pub flags: u16,
    pub ciaddr: Ipv4Addr,
    pub yiaddr: Ipv4Addr,
    pub siaddr: Ipv4Addr,
    pub giaddr: Ipv4Addr,
    pub chaddr: [u8; 6],
    pub msg_type: u8,
    pub server_id: Option<Ipv4Addr>,
    pub requested_ip: Option<Ipv4Addr>,
    pub subnet_mask: Option<Ipv4Addr>,
    pub router: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub domain: Option<String>,
    pub hostname: Option<String>,
    pub mtu: Option<u16>,
    pub lease_secs: Option<u32>,
    pub t1_secs: Option<u32>,
    pub t2_secs: Option<u32>,
}

impl DhcpV4Message {
    pub fn encode(&self) -> Vec<u8> {
        let mut buf = vec![0u8; 240];
        buf[0] = self.op;
        buf[1] = HTYPE_ETHERNET;
        buf[2] = HLEN_ETHERNET;
        buf[3] = 0;
        buf[4..8].copy_from_slice(&self.xid.to_be_bytes());
        buf[8..10].copy_from_slice(&self.secs.to_be_bytes());
        buf[10..12].copy_from_slice(&self.flags.to_be_bytes());
        buf[12..16].copy_from_slice(&self.ciaddr.octets());
        buf[16..20].copy_from_slice(&self.yiaddr.octets());
        buf[20..24].copy_from_slice(&self.siaddr.octets());
        buf[24..28].copy_from_slice(&self.giaddr.octets());
        buf[28..34].copy_from_slice(&self.chaddr);
        buf[236..240].copy_from_slice(&DHCP_MAGIC_COOKIE);

        // Option 53: Message Type
        buf.extend_from_slice(&[OPT_MSG_TYPE, 1, self.msg_type]);
        // Option 61: Client Identifier (type 1 + MAC)
        buf.push(OPT_CLIENT_ID);
        buf.push(7);
        buf.push(HTYPE_ETHERNET);
        buf.extend_from_slice(&self.chaddr);

        if let Some(req_ip) = self.requested_ip {
            buf.push(OPT_REQUESTED_IP);
            buf.push(4);
            buf.extend_from_slice(&req_ip.octets());
        }
        if let Some(sid) = self.server_id {
            buf.push(OPT_SERVER_ID);
            buf.push(4);
            buf.extend_from_slice(&sid.octets());
        }
        if let Some(ref host) = self.hostname {
            let hb = host.as_bytes();
            if !hb.is_empty() && hb.len() <= 255 {
                buf.push(OPT_HOSTNAME);
                buf.push(hb.len() as u8);
                buf.extend_from_slice(hb);
            }
        }
        if self.msg_type == DHCPDISCOVER || self.msg_type == DHCPREQUEST {
            let prl = [
                OPT_SUBNET_MASK,
                OPT_ROUTER,
                OPT_DNS,
                OPT_DOMAIN_NAME,
                OPT_MTU,
                OPT_LEASE_TIME,
                OPT_T1_RENEWAL,
                OPT_T2_REBINDING,
            ];
            buf.push(OPT_PARAM_REQ_LIST);
            buf.push(prl.len() as u8);
            buf.extend_from_slice(&prl);
        }
        buf.push(OPT_END);
        // RFC 2131 minimum BOOTP/DHCP frame payload padding to 300 bytes
        if buf.len() < 300 {
            buf.resize(300, 0);
        }
        buf
    }

    pub fn decode(raw: &[u8]) -> Option<Self> {
        if raw.len() < 240 || raw[236..240] != DHCP_MAGIC_COOKIE {
            return None;
        }
        let mut chaddr = [0u8; 6];
        chaddr.copy_from_slice(&raw[28..34]);
        let mut msg = Self {
            op: raw[0],
            xid: u32::from_be_bytes([raw[4], raw[5], raw[6], raw[7]]),
            secs: u16::from_be_bytes([raw[8], raw[9]]),
            flags: u16::from_be_bytes([raw[10], raw[11]]),
            ciaddr: Ipv4Addr::new(raw[12], raw[13], raw[14], raw[15]),
            yiaddr: Ipv4Addr::new(raw[16], raw[17], raw[18], raw[19]),
            siaddr: Ipv4Addr::new(raw[20], raw[21], raw[22], raw[23]),
            giaddr: Ipv4Addr::new(raw[24], raw[25], raw[26], raw[27]),
            chaddr,
            msg_type: 0,
            server_id: None,
            requested_ip: None,
            subnet_mask: None,
            router: None,
            dns: Vec::new(),
            domain: None,
            hostname: None,
            mtu: None,
            lease_secs: None,
            t1_secs: None,
            t2_secs: None,
        };

        let mut i = 240usize;
        while i < raw.len() {
            let code = raw[i];
            i += 1;
            if code == 0 {
                continue;
            }
            if code == OPT_END {
                break;
            }
            if i >= raw.len() {
                break;
            }
            let len = raw[i] as usize;
            i += 1;
            if i + len > raw.len() {
                break;
            }
            let val = &raw[i..i + len];
            i += len;
            match code {
                OPT_MSG_TYPE if len == 1 => msg.msg_type = val[0],
                OPT_SUBNET_MASK if len == 4 => {
                    msg.subnet_mask = Some(Ipv4Addr::new(val[0], val[1], val[2], val[3]));
                }
                OPT_ROUTER if len >= 4 => {
                    msg.router = Some(Ipv4Addr::new(val[0], val[1], val[2], val[3]));
                }
                OPT_DNS if len >= 4 => {
                    for chunk in val.chunks_exact(4) {
                        msg.dns
                            .push(Ipv4Addr::new(chunk[0], chunk[1], chunk[2], chunk[3]));
                    }
                }
                OPT_HOSTNAME => {
                    msg.hostname = Some(String::from_utf8_lossy(val).into_owned());
                }
                OPT_DOMAIN_NAME => {
                    msg.domain = Some(String::from_utf8_lossy(val).into_owned());
                }
                OPT_MTU if len == 2 => {
                    msg.mtu = Some(u16::from_be_bytes([val[0], val[1]]));
                }
                OPT_REQUESTED_IP if len == 4 => {
                    msg.requested_ip = Some(Ipv4Addr::new(val[0], val[1], val[2], val[3]));
                }
                OPT_LEASE_TIME if len == 4 => {
                    msg.lease_secs = Some(u32::from_be_bytes([val[0], val[1], val[2], val[3]]));
                }
                OPT_SERVER_ID if len == 4 => {
                    msg.server_id = Some(Ipv4Addr::new(val[0], val[1], val[2], val[3]));
                }
                OPT_T1_RENEWAL if len == 4 => {
                    msg.t1_secs = Some(u32::from_be_bytes([val[0], val[1], val[2], val[3]]));
                }
                OPT_T2_REBINDING if len == 4 => {
                    msg.t2_secs = Some(u32::from_be_bytes([val[0], val[1], val[2], val[3]]));
                }
                _ => {}
            }
        }
        if msg.msg_type == 0 {
            return None;
        }
        Some(msg)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DhcpClientState {
    Init,
    Selecting,
    Requesting,
    Bound,
    Renewing,
    Rebinding,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DhcpClientAction {
    None,
    Send(Vec<u8>),
    Bound(DhcpLease),
    LostLease(Vec<u8>), // Immediate new DISCOVER
}

pub struct DhcpClientMachine {
    pub state: DhcpClientState,
    pub mac: [u8; 6],
    pub hostname: String,
    pub xid: u32,
    pub offered_ip: Option<Ipv4Addr>,
    pub server_id: Option<Ipv4Addr>,
    pub lease: Option<DhcpLease>,
    pub last_tx_ms: u64,
    pub retry_count: u32,
}

impl DhcpClientMachine {
    pub fn new(mac: [u8; 6], hostname: &str, xid_seed: u32) -> Self {
        Self {
            state: DhcpClientState::Init,
            mac,
            hostname: hostname.to_string(),
            xid: xid_seed.max(1),
            offered_ip: None,
            server_id: None,
            lease: None,
            last_tx_ms: 0,
            retry_count: 0,
        }
    }

    pub fn build_discover(&mut self, now_ms: u64) -> Vec<u8> {
        self.state = DhcpClientState::Selecting;
        self.xid = self.xid.wrapping_add(0x9e37_79b9).max(1);
        self.last_tx_ms = now_ms;
        self.retry_count = 0;
        let msg = DhcpV4Message {
            op: BOOTREQUEST,
            xid: self.xid,
            secs: 0,
            flags: DHCP_FLAG_BROADCAST,
            ciaddr: Ipv4Addr::UNSPECIFIED,
            yiaddr: Ipv4Addr::UNSPECIFIED,
            siaddr: Ipv4Addr::UNSPECIFIED,
            giaddr: Ipv4Addr::UNSPECIFIED,
            chaddr: self.mac,
            msg_type: DHCPDISCOVER,
            server_id: None,
            requested_ip: None,
            subnet_mask: None,
            router: None,
            dns: Vec::new(),
            domain: None,
            hostname: Some(self.hostname.clone()),
            mtu: None,
            lease_secs: None,
            t1_secs: None,
            t2_secs: None,
        };
        msg.encode()
    }

    pub fn build_request(&mut self, now_ms: u64, renewing: bool) -> Vec<u8> {
        self.last_tx_ms = now_ms;
        let (ciaddr, req_ip, server_id, flags) = if renewing {
            let ip = self
                .lease
                .as_ref()
                .map(|l| l.ip)
                .unwrap_or(Ipv4Addr::UNSPECIFIED);
            (ip, None, None, 0)
        } else {
            (
                Ipv4Addr::UNSPECIFIED,
                self.offered_ip,
                self.server_id,
                DHCP_FLAG_BROADCAST,
            )
        };
        let msg = DhcpV4Message {
            op: BOOTREQUEST,
            xid: self.xid,
            secs: 0,
            flags,
            ciaddr,
            yiaddr: Ipv4Addr::UNSPECIFIED,
            siaddr: Ipv4Addr::UNSPECIFIED,
            giaddr: Ipv4Addr::UNSPECIFIED,
            chaddr: self.mac,
            msg_type: DHCPREQUEST,
            server_id,
            requested_ip: req_ip,
            subnet_mask: None,
            router: None,
            dns: Vec::new(),
            domain: None,
            hostname: Some(self.hostname.clone()),
            mtu: None,
            lease_secs: None,
            t1_secs: None,
            t2_secs: None,
        };
        msg.encode()
    }

    pub fn build_release(&mut self) -> Option<Vec<u8>> {
        let lease = self.lease.take()?;
        self.state = DhcpClientState::Init;
        let msg = DhcpV4Message {
            op: BOOTREQUEST,
            xid: self.xid.wrapping_add(1).max(1),
            secs: 0,
            flags: 0,
            ciaddr: lease.ip,
            yiaddr: Ipv4Addr::UNSPECIFIED,
            siaddr: Ipv4Addr::UNSPECIFIED,
            giaddr: Ipv4Addr::UNSPECIFIED,
            chaddr: self.mac,
            msg_type: DHCPRELEASE,
            server_id: Some(lease.server_id),
            requested_ip: None,
            subnet_mask: None,
            router: None,
            dns: Vec::new(),
            domain: None,
            hostname: None,
            mtu: None,
            lease_secs: None,
            t1_secs: None,
            t2_secs: None,
        };
        Some(msg.encode())
    }

    pub fn on_packet(&mut self, raw: &[u8], now_ms: u64) -> DhcpClientAction {
        let Some(pkt) = DhcpV4Message::decode(raw) else {
            return DhcpClientAction::None;
        };
        if pkt.op != BOOTREPLY || pkt.xid != self.xid || pkt.chaddr != self.mac {
            return DhcpClientAction::None;
        }
        match (self.state, pkt.msg_type) {
            (DhcpClientState::Selecting, DHCPOFFER) => {
                if pkt.yiaddr.is_unspecified() {
                    return DhcpClientAction::None;
                }
                self.offered_ip = Some(pkt.yiaddr);
                self.server_id = pkt.server_id.or(if !pkt.siaddr.is_unspecified() {
                    Some(pkt.siaddr)
                } else {
                    None
                });
                self.state = DhcpClientState::Requesting;
                self.retry_count = 0;
                DhcpClientAction::Send(self.build_request(now_ms, false))
            }
            (
                DhcpClientState::Requesting
                | DhcpClientState::Renewing
                | DhcpClientState::Rebinding,
                DHCPACK,
            ) => {
                if pkt.yiaddr.is_unspecified() {
                    return DhcpClientAction::None;
                }
                let lease_secs = pkt.lease_secs.unwrap_or(3600).max(60);
                let t1 = pkt.t1_secs.unwrap_or(lease_secs / 2);
                let t2 = pkt.t2_secs.unwrap_or((lease_secs * 7) / 8);
                let lease = DhcpLease {
                    ip: pkt.yiaddr,
                    subnet_mask: pkt
                        .subnet_mask
                        .unwrap_or(Ipv4Addr::new(255, 255, 255, 0)),
                    router: pkt.router,
                    dns: pkt.dns,
                    domain: pkt.domain,
                    mtu: pkt.mtu,
                    server_id: pkt
                        .server_id
                        .or(self.server_id)
                        .unwrap_or(pkt.siaddr),
                    lease_secs,
                    t1_secs: t1,
                    t2_secs: t2,
                    acquired_ms: now_ms,
                };
                self.server_id = Some(lease.server_id);
                self.offered_ip = Some(lease.ip);
                self.lease = Some(lease.clone());
                self.state = DhcpClientState::Bound;
                self.retry_count = 0;
                DhcpClientAction::Bound(lease)
            }
            (
                DhcpClientState::Requesting
                | DhcpClientState::Renewing
                | DhcpClientState::Rebinding,
                DHCPNAK,
            ) => {
                self.lease = None;
                self.offered_ip = None;
                self.server_id = None;
                let discover = self.build_discover(now_ms);
                DhcpClientAction::LostLease(discover)
            }
            _ => DhcpClientAction::None,
        }
    }

    pub fn on_tick(&mut self, now_ms: u64) -> DhcpClientAction {
        match self.state {
            DhcpClientState::Init => DhcpClientAction::Send(self.build_discover(now_ms)),
            DhcpClientState::Selecting | DhcpClientState::Requesting => {
                let backoff = (2000u64 << self.retry_count.min(4)).min(32_000);
                if now_ms.saturating_sub(self.last_tx_ms) >= backoff {
                    self.retry_count = self.retry_count.saturating_add(1);
                    if self.state == DhcpClientState::Requesting && self.retry_count >= 4 {
                        return DhcpClientAction::Send(self.build_discover(now_ms));
                    }
                    let pkt = if self.state == DhcpClientState::Selecting {
                        self.last_tx_ms = now_ms;
                        DhcpV4Message {
                            op: BOOTREQUEST,
                            xid: self.xid,
                            secs: (self.retry_count * 2) as u16,
                            flags: DHCP_FLAG_BROADCAST,
                            ciaddr: Ipv4Addr::UNSPECIFIED,
                            yiaddr: Ipv4Addr::UNSPECIFIED,
                            siaddr: Ipv4Addr::UNSPECIFIED,
                            giaddr: Ipv4Addr::UNSPECIFIED,
                            chaddr: self.mac,
                            msg_type: DHCPDISCOVER,
                            server_id: None,
                            requested_ip: None,
                            subnet_mask: None,
                            router: None,
                            dns: Vec::new(),
                            domain: None,
                            hostname: Some(self.hostname.clone()),
                            mtu: None,
                            lease_secs: None,
                            t1_secs: None,
                            t2_secs: None,
                        }
                        .encode()
                    } else {
                        self.build_request(now_ms, false)
                    };
                    return DhcpClientAction::Send(pkt);
                }
                DhcpClientAction::None
            }
            DhcpClientState::Bound => {
                if let Some(ref lease) = self.lease {
                    let elapsed_sec = now_ms.saturating_sub(lease.acquired_ms) / 1000;
                    if elapsed_sec >= lease.t1_secs as u64 {
                        self.state = DhcpClientState::Renewing;
                        self.retry_count = 0;
                        return DhcpClientAction::Send(self.build_request(now_ms, true));
                    }
                }
                DhcpClientAction::None
            }
            DhcpClientState::Renewing => {
                if let Some(ref lease) = self.lease {
                    let elapsed_sec = now_ms.saturating_sub(lease.acquired_ms) / 1000;
                    if elapsed_sec >= lease.t2_secs as u64 {
                        self.state = DhcpClientState::Rebinding;
                        return DhcpClientAction::Send(self.build_request(now_ms, false));
                    }
                    if now_ms.saturating_sub(self.last_tx_ms) >= 5000 {
                        return DhcpClientAction::Send(self.build_request(now_ms, true));
                    }
                }
                DhcpClientAction::None
            }
            DhcpClientState::Rebinding => {
                if let Some(ref lease) = self.lease {
                    let elapsed_sec = now_ms.saturating_sub(lease.acquired_ms) / 1000;
                    if elapsed_sec >= lease.lease_secs as u64 {
                        self.lease = None;
                        let discover = self.build_discover(now_ms);
                        return DhcpClientAction::LostLease(discover);
                    }
                    if now_ms.saturating_sub(self.last_tx_ms) >= 5000 {
                        return DhcpClientAction::Send(self.build_request(now_ms, false));
                    }
                }
                DhcpClientAction::None
            }
        }
    }
}

/// Run a complete UDP DHCPv4 DORA exchange against `server_addr` (usable with
/// `255.255.255.255:67` in production or `127.0.0.1:<port>` in unit tests).
pub fn run_dhcp4_dora_exchange(
    bind_addr: SocketAddrV4,
    server_addr: SocketAddrV4,
    mac: [u8; 6],
    hostname: &str,
    timeout: Duration,
) -> io::Result<DhcpLease> {
    let sock = UdpSocket::bind(bind_addr)?;
    let _ = sock.set_broadcast(true);
    sock.set_read_timeout(Some(timeout))?;

    let mut sm = DhcpClientMachine::new(mac, hostname, (monotonic_ms() as u32) ^ 0x5a7e_1337);
    let discover = sm.build_discover(monotonic_ms());
    sock.send_to(&discover, server_addr)?;

    let mut buf = [0u8; 1500];
    let deadline = monotonic_ms() + timeout.as_millis() as u64 * 2;
    while monotonic_ms() <= deadline {
        let (n, _) = sock.recv_from(&mut buf)?;
        match sm.on_packet(&buf[..n], monotonic_ms()) {
            DhcpClientAction::Send(pkt) => {
                sock.send_to(&pkt, server_addr)?;
            }
            DhcpClientAction::Bound(lease) => return Ok(lease),
            DhcpClientAction::LostLease(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "DHCP server replied with NAK",
                ));
            }
            DhcpClientAction::None => {}
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "DHCPv4 DORA exchange timed out",
    ))
}

// ============================================================================
// RFC 8415 DHCPv6 Solicit Codec (minimal prefix delegation + IA_NA)
// ============================================================================

pub const DHCPV6_SOLICIT: u8 = 1;
pub const DHCPV6_ADVERTISE: u8 = 2;
pub const DHCPV6_OPT_CLIENTID: u16 = 1;
pub const DHCPV6_OPT_SERVERID: u16 = 2;
pub const DHCPV6_OPT_IA_NA: u16 = 3;
pub const DHCPV6_OPT_ORO: u16 = 6;
pub const DHCPV6_OPT_ELAPSED_TIME: u16 = 8;
pub const DHCPV6_OPT_IA_PD: u16 = 25;

pub fn build_dhcpv6_solicit(tx_id: [u8; 3], mac: [u8; 6], iaid: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.push(DHCPV6_SOLICIT);
    out.extend_from_slice(&tx_id);

    // Client Identifier (DUID-LL: type=3, hwtype=1, mac)
    out.extend_from_slice(&DHCPV6_OPT_CLIENTID.to_be_bytes());
    out.extend_from_slice(&10u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&mac);

    // Elapsed time = 0
    out.extend_from_slice(&DHCPV6_OPT_ELAPSED_TIME.to_be_bytes());
    out.extend_from_slice(&2u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());

    // IA_NA (request non-temporary address)
    out.extend_from_slice(&DHCPV6_OPT_IA_NA.to_be_bytes());
    out.extend_from_slice(&12u16.to_be_bytes());
    out.extend_from_slice(&iaid.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // T1
    out.extend_from_slice(&0u32.to_be_bytes()); // T2

    // IA_PD (request delegated prefix for LAN)
    out.extend_from_slice(&DHCPV6_OPT_IA_PD.to_be_bytes());
    out.extend_from_slice(&12u16.to_be_bytes());
    out.extend_from_slice(&iaid.wrapping_add(1).to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());

    // Option Request Option: DNS recursive name server (23) + domain search (24)
    out.extend_from_slice(&DHCPV6_OPT_ORO.to_be_bytes());
    out.extend_from_slice(&4u16.to_be_bytes());
    out.extend_from_slice(&23u16.to_be_bytes());
    out.extend_from_slice(&24u16.to_be_bytes());

    out
}

// ============================================================================
// RFC 2516 PPPoE Discovery Codec (PADI/PADO/PADR/PADS/PADT) + pppd Supervisor
// ============================================================================

pub const ETH_P_PPP_DISC: u16 = 0x8863;
pub const PPPOE_VER_TYPE: u8 = 0x11;
pub const PPPOE_CODE_PADI: u8 = 0x09;
pub const PPPOE_CODE_PADO: u8 = 0x07;
pub const PPPOE_CODE_PADR: u8 = 0x19;
pub const PPPOE_CODE_PADS: u8 = 0x65;
pub const PPPOE_CODE_PADT: u8 = 0xa7;

pub const PPPOE_TAG_END_OF_LIST: u16 = 0x0000;
pub const PPPOE_TAG_SERVICE_NAME: u16 = 0x0101;
pub const PPPOE_TAG_AC_NAME: u16 = 0x0102;
pub const PPPOE_TAG_HOST_UNIQ: u16 = 0x0103;
pub const PPPOE_TAG_AC_COOKIE: u16 = 0x0104;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PppoeDiscoveryFrame {
    pub dst_mac: [u8; 6],
    pub src_mac: [u8; 6],
    pub code: u8,
    pub session_id: u16,
    pub service_name: Vec<u8>,
    pub ac_name: Option<String>,
    pub host_uniq: Option<Vec<u8>>,
    pub ac_cookie: Option<Vec<u8>>,
}

impl PppoeDiscoveryFrame {
    pub fn new_padi(src_mac: [u8; 6], service_name: &str, host_uniq: u32) -> Self {
        Self {
            dst_mac: [0xff; 6],
            src_mac,
            code: PPPOE_CODE_PADI,
            session_id: 0,
            service_name: service_name.as_bytes().to_vec(),
            ac_name: None,
            host_uniq: Some(host_uniq.to_be_bytes().to_vec()),
            ac_cookie: None,
        }
    }

    pub fn new_padr(
        src_mac: [u8; 6],
        ac_mac: [u8; 6],
        service_name: &[u8],
        host_uniq: &[u8],
        ac_cookie: Option<&[u8]>,
    ) -> Self {
        Self {
            dst_mac: ac_mac,
            src_mac,
            code: PPPOE_CODE_PADR,
            session_id: 0,
            service_name: service_name.to_vec(),
            ac_name: None,
            host_uniq: Some(host_uniq.to_vec()),
            ac_cookie: ac_cookie.map(|c| c.to_vec()),
        }
    }

    pub fn new_padt(src_mac: [u8; 6], ac_mac: [u8; 6], session_id: u16) -> Self {
        Self {
            dst_mac: ac_mac,
            src_mac,
            code: PPPOE_CODE_PADT,
            session_id,
            service_name: Vec::new(),
            ac_name: None,
            host_uniq: None,
            ac_cookie: None,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut tags = Vec::new();
        if self.code != PPPOE_CODE_PADT {
            tags.extend_from_slice(&PPPOE_TAG_SERVICE_NAME.to_be_bytes());
            tags.extend_from_slice(&(self.service_name.len() as u16).to_be_bytes());
            tags.extend_from_slice(&self.service_name);
        }
        if let Some(ref ac) = self.ac_name {
            let b = ac.as_bytes();
            tags.extend_from_slice(&PPPOE_TAG_AC_NAME.to_be_bytes());
            tags.extend_from_slice(&(b.len() as u16).to_be_bytes());
            tags.extend_from_slice(b);
        }
        if let Some(ref hu) = self.host_uniq {
            tags.extend_from_slice(&PPPOE_TAG_HOST_UNIQ.to_be_bytes());
            tags.extend_from_slice(&(hu.len() as u16).to_be_bytes());
            tags.extend_from_slice(hu);
        }
        if let Some(ref ck) = self.ac_cookie {
            tags.extend_from_slice(&PPPOE_TAG_AC_COOKIE.to_be_bytes());
            tags.extend_from_slice(&(ck.len() as u16).to_be_bytes());
            tags.extend_from_slice(ck);
        }

        let mut frame = Vec::with_capacity(14 + 6 + tags.len());
        frame.extend_from_slice(&self.dst_mac);
        frame.extend_from_slice(&self.src_mac);
        frame.extend_from_slice(&ETH_P_PPP_DISC.to_be_bytes());
        frame.push(PPPOE_VER_TYPE);
        frame.push(self.code);
        frame.extend_from_slice(&self.session_id.to_be_bytes());
        frame.extend_from_slice(&(tags.len() as u16).to_be_bytes());
        frame.extend_from_slice(&tags);
        frame
    }

    pub fn decode(raw: &[u8]) -> Option<Self> {
        if raw.len() < 20 {
            return None;
        }
        let ethertype = u16::from_be_bytes([raw[12], raw[13]]);
        if ethertype != ETH_P_PPP_DISC || raw[14] != PPPOE_VER_TYPE {
            return None;
        }
        let mut dst_mac = [0u8; 6];
        let mut src_mac = [0u8; 6];
        dst_mac.copy_from_slice(&raw[0..6]);
        src_mac.copy_from_slice(&raw[6..12]);
        let code = raw[15];
        let session_id = u16::from_be_bytes([raw[16], raw[17]]);
        let payload_len = u16::from_be_bytes([raw[18], raw[19]]) as usize;
        if 20 + payload_len > raw.len() {
            return None;
        }
        let mut service_name = Vec::new();
        let mut ac_name = None;
        let mut host_uniq = None;
        let mut ac_cookie = None;

        let mut i = 20usize;
        let end = 20 + payload_len;
        while i + 4 <= end {
            let tag_type = u16::from_be_bytes([raw[i], raw[i + 1]]);
            let tag_len = u16::from_be_bytes([raw[i + 2], raw[i + 3]]) as usize;
            i += 4;
            if tag_type == PPPOE_TAG_END_OF_LIST || i + tag_len > end {
                break;
            }
            let val = &raw[i..i + tag_len];
            i += tag_len;
            match tag_type {
                PPPOE_TAG_SERVICE_NAME => service_name = val.to_vec(),
                PPPOE_TAG_AC_NAME => {
                    ac_name = Some(String::from_utf8_lossy(val).into_owned());
                }
                PPPOE_TAG_HOST_UNIQ => host_uniq = Some(val.to_vec()),
                PPPOE_TAG_AC_COOKIE => ac_cookie = Some(val.to_vec()),
                _ => {}
            }
        }

        Some(Self {
            dst_mac,
            src_mac,
            code,
            session_id,
            service_name,
            ac_name,
            host_uniq,
            ac_cookie,
        })
    }
}

#[derive(Clone, Debug)]
pub struct PppoeSessionSpec {
    pub ifname: String,
    pub unit: u32,
    pub username: String,
    pub password: String,
    pub service: Option<String>,
    pub mtu: u32,
}

impl PppoeSessionSpec {
    /// Generates exact CLI arguments for minimal kernel-PPPoE `pppd`.
    pub fn build_pppd_args(&self) -> Vec<String> {
        let mut args = vec![
            "nodetach".to_string(),
            "plugin".to_string(),
            "pppoe.so".to_string(),
            format!("nic-{}", self.ifname),
            "unit".to_string(),
            self.unit.to_string(),
            "user".to_string(),
            self.username.clone(),
            "password".to_string(),
            self.password.clone(),
            "mtu".to_string(),
            self.mtu.min(1492).to_string(),
            "mru".to_string(),
            self.mtu.min(1492).to_string(),
            "noipdefault".to_string(),
            "usepeerdns".to_string(),
            "nodefaultroute".to_string(),
            "persist".to_string(),
            "maxfail".to_string(),
            "0".to_string(),
            "lcp-echo-interval".to_string(),
            "5".to_string(),
            "lcp-echo-failure".to_string(),
            "3".to_string(),
            "noauth".to_string(),
        ];
        if let Some(ref svc) = self.service {
            if !svc.is_empty() {
                args.push("rp_pppoe_service".to_string());
                args.push(svc.clone());
            }
        }
        args
    }
}

pub struct PppoeSupervisor {
    pub spec: PppoeSessionSpec,
    child: Option<Child>,
}

impl PppoeSupervisor {
    pub fn new(spec: PppoeSessionSpec) -> Self {
        Self { spec, child: None }
    }

    pub fn start(&mut self) -> io::Result<u32> {
        if let Some(ref mut ch) = self.child {
            if ch.try_wait()?.is_none() {
                return Ok(ch.id());
            }
        }
        let args = self.spec.build_pppd_args();
        let child = Command::new("pppd")
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let pid = child.id();
        self.child = Some(child);
        Ok(pid)
    }

    pub fn is_running(&mut self) -> bool {
        if let Some(ref mut ch) = self.child {
            matches!(ch.try_wait(), Ok(None))
        } else {
            false
        }
    }

    pub fn stop(&mut self) {
        if let Some(mut ch) = self.child.take() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
    }
}

impl Drop for PppoeSupervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Active native RFC 2516 PPPoE Access Concentrator discovery check (`PADI` -> `PADO`)
/// over `AF_PACKET` (`ETH_P_PPP_DISC = 0x8863`).
pub fn probe_pppoe_ac(
    ifname: &str,
    src_mac: [u8; 6],
    service: &str,
    timeout: Duration,
) -> io::Result<PppoeDiscoveryFrame> {
    let ifindex = ifname_to_index(ifname);
    if ifindex == 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("pppoe interface {ifname} not found"),
        ));
    }
    let proto_be = ETH_P_PPP_DISC.to_be();
    let fd = unsafe { socket(AF_PACKET, SOCK_RAW | SOCK_CLOEXEC, proto_be as c_int) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let tv = timeval {
        tv_sec: timeout.as_secs() as _,
        tv_usec: timeout.subsec_micros() as _,
    };
    unsafe {
        setsockopt(
            fd,
            SOL_SOCKET,
            SO_RCVTIMEO,
            &tv as *const _ as *const c_void,
            std::mem::size_of::<timeval>() as socklen_t,
        );
    }
    let sll = sockaddr_ll {
        sll_family: AF_PACKET as u16,
        sll_protocol: proto_be,
        sll_ifindex: ifindex as c_int,
        sll_hatype: 0,
        sll_pkttype: 0,
        sll_halen: 6,
        sll_addr: [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0, 0],
    };
    let brc = unsafe {
        bind(
            fd,
            &sll as *const sockaddr_ll as *const c_void,
            std::mem::size_of::<sockaddr_ll>() as socklen_t,
        )
    };
    if brc < 0 {
        let err = io::Error::last_os_error();
        unsafe { close(fd) };
        return Err(err);
    }

    let uniq = (monotonic_ms() as u32) ^ 0x5a57_2516;
    let padi = PppoeDiscoveryFrame::new_padi(src_mac, service, uniq);
    let wire = padi.encode();
    let sent = unsafe {
        sendto(
            fd,
            wire.as_ptr() as *const c_void,
            wire.len(),
            0,
            &sll as *const sockaddr_ll as *const c_void,
            std::mem::size_of::<sockaddr_ll>() as socklen_t,
        )
    };
    if sent < 0 {
        let err = io::Error::last_os_error();
        unsafe { close(fd) };
        return Err(err);
    }

    let mut rx = [0u8; 1514];
    let deadline = monotonic_ms() + timeout.as_millis() as u64;
    while monotonic_ms() <= deadline {
        let n = unsafe {
            recvfrom(
                fd,
                rx.as_mut_ptr() as *mut c_void,
                rx.len(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if n <= 0 {
            break;
        }
        if let Some(frame) = PppoeDiscoveryFrame::decode(&rx[..n as usize]) {
            if frame.code == PPPOE_CODE_PADO
                && frame.dst_mac == src_mac
                && frame.host_uniq.as_deref() == Some(&uniq.to_be_bytes()[..])
            {
                unsafe { close(fd) };
                return Ok(frame);
            }
        }
    }
    unsafe { close(fd) };
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "no PPPoE PADO received from Access Concentrator",
    ))
}
