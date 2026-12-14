// SPDX-License-Identifier: GPL-2.0-only
//! Pure `TAGH0201` factory parameter partition binary parser (100% parity with `uci_cfg.c`).

use crate::crypto::secure_zero;
use crate::sys_linux::ENODATA;
use crate::types::FactoryInfo;
use zte_sys::libc_ffi::{EINVAL, ENOENT};

const TAGH_MAGIC: &[u8; 8] = b"TAGH0201";

#[inline]
fn rd_le16(buf: &[u8], pos: usize) -> u16 {
    u16::from_le_bytes([buf[pos], buf[pos + 1]])
}

#[inline]
fn tagh_valid_hdr(buf: &[u8], pos: usize) -> bool {
    if pos + 6 > buf.len() {
        return false;
    }
    let t = rd_le16(buf, pos);
    let l = rd_le16(buf, pos + 2);
    let m = rd_le16(buf, pos + 4);
    t > 0 && t < 65535 && l > 0 && l <= 256 && l == m && (pos + 6 + (l as usize) <= buf.len())
}

fn tagh_copy_ascii(src: &[u8], max_len: usize, allow_space: bool) -> String {
    let mut out = String::with_capacity(src.len().min(max_len));
    for &c in src {
        if out.len() >= max_len || c == 0 {
            break;
        }
        let ok = if allow_space {
            (32..=126).contains(&c)
        } else {
            (33..=126).contains(&c)
        };
        if ok {
            out.push(c as char);
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

pub fn is_valid_gpon_sn12(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 12 {
        return false;
    }
    if !b[0..4].iter().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    if !b[4..12].iter().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    if s[0..4].eq_ignore_ascii_case("RCOM") {
        return false;
    }
    if s[4..12].eq_ignore_ascii_case("00000000") || s[4..12].eq_ignore_ascii_case("FFFFFFFF") {
        return false;
    }
    true
}

pub fn is_valid_vendor_vssn(vendor_id: &str, vssn: &str) -> bool {
    if vendor_id.len() != 4 || vssn.len() != 8 {
        return false;
    }
    let combined = format!("{vendor_id}{vssn}");
    is_valid_gpon_sn12(&combined)
}

/// Parses a raw `TAGH0201` parameter tag buffer into `FactoryInfo`.
/// Bounds-checked and immune to out-of-bounds reads or malformed TLV lengths.
pub fn parse_paramtag_buf(buf: &[u8]) -> Result<FactoryInfo, i32> {
    if buf.len() < 26 {
        return Err(-EINVAL);
    }

    // Find the LAST TAGH0201 header (matches C loop scanning up to len - 20)
    let mut pos: Option<usize> = None;
    let mut i = 0usize;
    while i + 20 <= buf.len() {
        if &buf[i..i + 8] == TAGH_MAGIC {
            pos = Some(i + 20);
        }
        i += 1;
    }
    let mut cur = match pos {
        Some(p) => p,
        None => return Err(-ENOENT),
    };

    let mut out = FactoryInfo::default();
    let mut gpon_pw_buf = Vec::<u8>::new();

    while cur + 6 <= buf.len() {
        if !tagh_valid_hdr(buf, cur) {
            if tagh_valid_hdr(buf, cur + 1) {
                cur += 1;
            } else if tagh_valid_hdr(buf, cur + 2) {
                cur += 2;
            } else if tagh_valid_hdr(buf, cur + 3) {
                cur += 3;
            } else {
                break;
            }
        }
        let tag = rd_le16(buf, cur);
        let vlen = rd_le16(buf, cur + 2) as usize;
        let val = &buf[cur + 6..cur + 6 + vlen];

        match tag {
            256 => {
                if vlen >= 6
                    && (val[0] & 0x01) == 0
                    && (val[0] | val[1] | val[2] | val[3] | val[4] | val[5]) != 0
                {
                    out.mac = format!(
                        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        val[0], val[1], val[2], val[3], val[4], val[5]
                    );
                }
            }
            512 => {
                out.sn = tagh_copy_ascii(val, 19, false);
            }
            515 | 32775 => {
                out.hw_ver = tagh_copy_ascii(val, 31, true);
            }
            516 | 32774 => {
                out.model = tagh_copy_ascii(val, 63, true);
            }
            2176 => {
                out.vendor_id = tagh_copy_ascii(val, 7, false);
            }
            2177 => {
                out.vssn = tagh_copy_ascii(val, 15, false);
            }
            2179 => {
                out.regid = tagh_copy_ascii(val, 79, false);
            }
            2180 => {
                let s = tagh_copy_ascii(val, 23, false);
                secure_zero(&mut gpon_pw_buf);
                gpon_pw_buf = s.into_bytes();
            }
            2181 => {
                out.loid = tagh_copy_ascii(val, 31, false);
            }
            2182 => {
                out.loid_passwd = tagh_copy_ascii(val, 23, false);
            }
            _ => {}
        }
        cur += 6 + vlen;
    }

    // G7615 CU (V1.1): tag 512 may hold a 19-char barcode while tags 2176+2177 hold the GPON SN.
    if (out.sn.is_empty() || !is_valid_gpon_sn12(&out.sn))
        && is_valid_vendor_vssn(&out.vendor_id, &out.vssn)
    {
        out.sn = format!("{}{}", &out.vendor_id[..4], &out.vssn[..8]);
    } else if out.sn.is_empty() && !out.vendor_id.is_empty() && !out.vssn.is_empty() {
        let v: String = out.vendor_id.chars().take(4).collect();
        let s: String = out.vssn.chars().take(15).collect();
        out.sn = format!("{v}{s}");
    }

    if out.sn.is_empty() && out.mac.is_empty() {
        secure_zero(&mut gpon_pw_buf);
        return Err(-ENODATA);
    }

    // F7005MV3: tag 512 holds the real 12-char GPON SN while tags 2176/2177 hold RCOM placeholders.
    if is_valid_gpon_sn12(&out.sn)
        && (out.vendor_id.is_empty()
            || out.vendor_id.len() < 4
            || !out.sn[..4].eq_ignore_ascii_case(&out.vendor_id[..4]))
    {
        out.vendor_id = out.sn[..4].to_string();
        out.vssn = out.sn[4..12].to_string();
    }

    if !out.loid.is_empty() && out.loid_passwd.is_empty() && !gpon_pw_buf.is_empty() {
        if let Ok(pw) = std::str::from_utf8(&gpon_pw_buf) {
            out.loid_passwd = pw.to_string();
        }
    }

    secure_zero(&mut gpon_pw_buf);
    out.valid = true;
    Ok(out)
}
