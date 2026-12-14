// SPDX-License-Identifier: GPL-2.0-only
//! Atomic MLO in-place merge, backup integrity verification, hostapd readiness, and rollback engine.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::common::{
    command_exists, create_temp_dir, create_temp_file, fs_sync, has_sysroot, list_dir_prefixed,
    resolve_path, run_cmd_status_code, run_cmd_stdout, set_mode, sha256_hex, write_file_mode,
};
use crate::uci_compat::{uci_quote, UciDoc, UciOrderedSection, UciValue};
use crate::wifi7::parsers::{
    allocate_addresses_from_seed, check_hostapd_original_ap, extract_macs_into,
    format_sha256_manifest, has_control_bytes, is_allowed_ap_option, is_supported_encryption,
    is_supported_htmode, is_valid_copyable_bool_val, parse_existing_aps, parse_iw_mld_links,
    parse_valid_seed_mac, COPYABLE_OPTIONS, IFNAME, LEGACY_OWNER, OWNER, SECTION,
};

pub const CFG_PATH: &str = "/etc/config/wireless";
pub const STATE_DIR: &str = "/var/run/zte-wifi7";
pub const BACKUP_DIR: &str = "/etc/config/.zte-wifi7-original";
const BACKUP_FILES: [&str; 5] = ["original", "aps", "enabled", "owner", "manifest"];

#[derive(Clone, Debug, Default)]
pub struct MloState {
    pub supported: bool,
    pub configured: bool,
    pub managed: bool,
    pub legacy: bool,
    pub active: bool,
    pub links: u32,
    pub pending: bool,
    pub ssid: String,
    pub reason: String,
    pub last_error: String,
}

#[derive(Clone, Debug, Default)]
pub struct ExpectedAp {
    pub ssid: String,
    pub addr_lower: String,
}

#[derive(Clone, Debug, Default)]
pub struct PreflightPlan {
    pub snapshot_bytes: Vec<u8>,
    pub snapshot_doc: UciDoc,
    pub low_dev: String,
    pub high_dev: String,
    pub low_ap_idx: Option<usize>,
    pub source_ap_idx: Option<usize>,
    pub copy_opts: Vec<(String, String)>,
}

pub struct Wifi7Context {
    pub state: MloState,
    pub plan: PreflightPlan,
    pub saved: bool,
    pub saved_manifest: Option<Vec<u8>>,
    pub changed: bool,
    pub before_aps: Vec<(String, u8)>,
    pub expect_2: Option<ExpectedAp>,
    pub expect_5: Option<ExpectedAp>,
    pub aps_bytes: Vec<u8>,
    pub original_bytes: Vec<u8>,
    pub candidate_bytes: Vec<u8>,
    pub failure: String,
}

impl Default for Wifi7Context {
    fn default() -> Self {
        Self::new()
    }
}

impl Wifi7Context {
    pub fn new() -> Self {
        Self {
            state: MloState::default(),
            plan: PreflightPlan::default(),
            saved: false,
            saved_manifest: None,
            changed: false,
            before_aps: Vec::new(),
            expect_2: None,
            expect_5: None,
            aps_bytes: Vec::new(),
            original_bytes: Vec::new(),
            candidate_bytes: Vec::new(),
            failure: String::new(),
        }
    }

    pub fn prepare(&mut self) {
        self.plan = PreflightPlan::default();
        let cfg = resolve_path(CFG_PATH);
        let Ok(meta) = fs::symlink_metadata(&cfg) else {
            self.state.reason = "无线配置不可读取或格式异常".to_string();
            return;
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            self.state.reason = "无线配置不可读取或格式异常".to_string();
            return;
        }
        let Ok(bytes) = fs::read(&cfg) else {
            self.state.reason = "无线配置不可读取或格式异常".to_string();
            return;
        };
        let Ok(text) = String::from_utf8(bytes.clone()) else {
            self.state.reason = "无线配置不可读取或格式异常".to_string();
            return;
        };
        let Ok(doc) = UciDoc::parse_strict(&text) else {
            self.state.reason = "无线配置不可读取或格式异常".to_string();
            return;
        };
        self.plan.snapshot_bytes = bytes;
        self.plan.snapshot_doc = doc;
        self.preflight();
        if has_staged_uci() {
            self.state.supported = false;
            self.state.reason = "请先应用或撤销其他待提交的 UCI 配置".to_string();
        }
    }

    fn preflight(&mut self) {
        // Case 1: Managed (or conflicting) zte_wifi7_mlo section already exists.
        if let Some(sec) = self.plan.snapshot_doc.section_by_name(SECTION).cloned() {
            match sec.get_option("zte_owner") {
                Some(LEGACY_OWNER) => self.state.legacy = true,
                Some(OWNER) => {}
                _ => {
                    self.state.reason = "同名配置由其他工具管理，未修改".to_string();
                    return;
                }
            }
            if sec.stype != "wifi-iface"
                || sec.get_option("ifname") != Some(IFNAME)
                || sec.get_option("mode") != Some("ap")
                || sec.get_option("mlo") != Some("1")
            {
                self.state.reason = "专用配置名称已被占用，未修改现有接口".to_string();
                return;
            }
            self.state.managed = true;
            self.state.configured = sec.is_enabled();
            self.state.ssid = sec.get_option("ssid").unwrap_or("").to_string();
            self.refresh_runtime();
            if self.state.legacy {
                self.state.reason = "检测到旧版独立热点，只能关闭并移除旧配置".to_string();
            } else if !self.valid_backup(&sec) {
                self.state.reason =
                    "恢复快照缺失、损坏或托管配置已更改，已停止自动切换".to_string();
                return;
            } else if !self.state.active {
                self.state.reason =
                    "双频 MLO 尚未就绪，请检查两条链路或关闭以恢复原热点".to_string();
            }
            self.state.supported = true;
            return;
        }

        // Case 2: Candidate preflight for enabling in-place MLO.
        let backup = resolve_path(BACKUP_DIR);
        if fs::symlink_metadata(&backup).is_ok() {
            self.state.reason = "发现未完成操作的恢复快照，请先核对原无线配置".to_string();
            return;
        }
        if !command_exists("hostapd_cli") {
            self.state.reason = "缺少无线状态或配置校验工具".to_string();
            return;
        }
        if !command_exists("iw") || !command_exists("wifi") || !ubus_has_mld_set() {
            self.state.reason = "无线服务尚未提供 MLD 接口，请先检查双频热点和 hostapd".to_string();
            return;
        }
        if iw_dev_info_ok(IFNAME) || resolve_path(&format!("/sys/class/net/{IFNAME}")).exists() {
            self.state.reason = "专用接口名已被占用，未修改现有接口".to_string();
            return;
        }

        // Discover unambiguous 2g & 5g mac80211 EHT radios.
        let mut low_sec: Option<&UciOrderedSection> = None;
        let mut high_sec: Option<&UciOrderedSection> = None;
        for dev in self.plan.snapshot_doc.sections_by_type("wifi-device") {
            if !dev.is_enabled() || dev.get_option("type") != Some("mac80211") {
                continue;
            }
            let Some(ht) = dev.get_option("htmode") else {
                continue;
            };
            if !is_supported_htmode(ht) {
                continue;
            }
            match dev.get_option("band") {
                Some("2g") => {
                    if low_sec.is_some() {
                        self.state.reason = "检测到多个 2.4 GHz 射频，无法安全选择".to_string();
                        return;
                    }
                    low_sec = Some(dev);
                }
                Some("5g") => {
                    if high_sec.is_some() {
                        self.state.reason = "检测到多个 5 GHz 射频，无法安全选择".to_string();
                        return;
                    }
                    high_sec = Some(dev);
                }
                _ => {}
            }
        }

        let (Some(low), Some(high)) = (low_sec, high_sec) else {
            self.state.reason =
                "请先开启 2.4 GHz 和 5 GHz，并将两路均设为 802.11be（EHT）".to_string();
            return;
        };
        let path2 = low.get_option("path").or_else(|| low.get_option("phy"));
        let path5 = high.get_option("path").or_else(|| high.get_option("phy"));
        let idx2 = low.get_option("radio");
        let idx5 = high.get_option("radio");
        let radios_pair_ok = matches!((idx2, idx5), (Some("0"), Some("1")) | (Some("1"), Some("0")));
        if path2.map_or(true, |s| s.is_empty()) || path2 != path5 || !radios_pair_ok {
            self.state.reason =
                "两路射频需要位于同一无线设备，且 radio 编号应分别为 0 和 1".to_string();
            return;
        }
        let low_name = low.id().to_string();
        let high_name = high.id().to_string();

        // Refuse wifi-vlan / wifi-station policies.
        if self
            .plan
            .snapshot_doc
            .sections
            .iter()
            .any(|s| s.stype == "wifi-vlan" || s.stype == "wifi-station")
        {
            self.state.reason = "存在无线 VLAN 或单站策略，无法无损合并".to_string();
            return;
        }

        // Validate every wifi-iface and select the unambiguous 2g & 5g LAN AP pair.
        let mut low_ap_idx: Option<usize> = None;
        let mut source_ap_idx: Option<usize> = None;
        let mut occupied = false;

        for (idx, sec) in self.plan.snapshot_doc.sections.iter().enumerate() {
            if sec.stype != "wifi-iface" {
                continue;
            }
            let devices = sec.get_str_joined("device").unwrap_or_default();
            if matches!(
                sec.get_str_joined("mlo").as_deref(),
                Some("1" | "true" | "on" | "yes")
            ) || devices.contains(' ')
            {
                occupied = true;
            }
            if occupied || sec.get_option("ifname") == Some(IFNAME) {
                self.state.reason = "检测到自建多链路配置或同名接口，已保留原配置".to_string();
                return;
            }
            if !sec.is_enabled() || sec.get_option("mode") != Some("ap") {
                continue;
            }
            if devices == low_name {
                if low_ap_idx.is_some() {
                    self.state.reason = "2.4 GHz 有多个运行热点，无法安全合并".to_string();
                    return;
                }
                low_ap_idx = Some(idx);
            } else if devices == high_name {
                if source_ap_idx.is_some() {
                    self.state.reason = "5 GHz 有多个运行热点，无法安全合并".to_string();
                    return;
                }
                source_ap_idx = Some(idx);
            } else {
                continue;
            }

            if sec.get_option("network") != Some("lan") {
                self.state.reason =
                    "两个热点都必须直接接入 LAN，不能自动切换 VLAN 或访客网络".to_string();
                return;
            }
            if !sec
                .get_option("encryption")
                .map_or(false, is_supported_encryption)
            {
                self.state.reason = "仅支持同名的 WPA3-SAE 或 WPA2/WPA3 混合热点".to_string();
                return;
            }
            match sec.get_option("ocv") {
                None | Some("") | Some("0") => {}
                _ => {
                    self.state.reason =
                        "已启用或无法识别 OCV，不能降低信道验证策略，未合并".to_string();
                    return;
                }
            }
            match sec.get_option("ieee80211r") {
                None | Some("") | Some("0") | Some("off") | Some("no") | Some("false") => {}
                _ => {
                    self.state.reason =
                        "原热点启用了 802.11r，当前 MLO 无法保留快速漫游".to_string();
                    return;
                }
            }
            for opt in sec.option_keys() {
                if !is_allowed_ap_option(opt) {
                    self.state.reason =
                        "热点含访问控制、VLAN 或其他无法安全合并的设置，请保留原配置".to_string();
                    return;
                }
            }
        }

        let (Some(src_idx), Some(low_idx)) = (source_ap_idx, low_ap_idx) else {
            self.state.reason = "需启用一对同名同口令的 2.4 GHz 和 5 GHz 主热点".to_string();
            return;
        };

        let src_sec = &self.plan.snapshot_doc.sections[src_idx];
        let low_sec = &self.plan.snapshot_doc.sections[low_idx];
        let key = src_sec.get_option("key").unwrap_or("");
        let ssid = src_sec.get_option("ssid").unwrap_or("");
        let low_key = low_sec.get_option("key").unwrap_or("");
        let low_ssid = low_sec.get_option("ssid").unwrap_or("");

        self.state.ssid = ssid.to_string();

        let key_len = key.len();
        let ssid_len = ssid.len();
        if !(8..=63).contains(&key_len)
            || ssid_len == 0
            || ssid_len > 32
            || ssid != low_ssid
            || key != low_key
            || has_control_bytes(key)
            || has_control_bytes(ssid)
            || !is_single_line_option(src_sec, "key")
            || !is_single_line_option(src_sec, "ssid")
            || !is_single_line_option(low_sec, "key")
            || !is_single_line_option(low_sec, "ssid")
        {
            self.state.reason =
                "两路热点名称和共享口令必须一致，口令长度为 8 至 63 字节".to_string();
            return;
        }

        let mut copy_opts = Vec::new();
        for opt in COPYABLE_OPTIONS {
            let v_src = src_sec.get_str_joined(opt).unwrap_or_default();
            let v_low = low_sec.get_str_joined(opt).unwrap_or_default();
            if v_src != v_low {
                self.state.reason =
                    "两路热点的 OCV、可见性、隔离或漫游选项不一致，无法无损合并".to_string();
                return;
            }
            if !v_src.is_empty() {
                if !is_valid_copyable_bool_val(&v_src) {
                    self.state.reason = "存在不支持的热点选项值".to_string();
                    return;
                }
                copy_opts.push((opt.to_string(), v_src));
            }
        }

        self.plan.low_dev = low_name;
        self.plan.high_dev = high_name;
        self.plan.low_ap_idx = Some(low_idx);
        self.plan.source_ap_idx = Some(src_idx);
        self.plan.copy_opts = copy_opts;
        self.state.supported = true;
        self.state.reason =
            "原位合并为双频 WPA3-SAE 热点，强制 PMF；仅支持 WPA2 的终端将断开".to_string();
    }

    pub fn refresh_runtime(&mut self) {
        self.state.links = 0;
        self.state.active = false;
        if !self.state.managed {
            return;
        }
        let links = run_cmd_stdout("iw", &["dev", IFNAME, "info"])
            .map(|s| parse_iw_mld_links(&s))
            .unwrap_or(0);
        self.state.links = links;
        if links == 2
            && self.state.configured
            && hostapd_link_enabled(IFNAME, "0")
            && hostapd_link_enabled(IFNAME, "1")
        {
            self.state.active = true;
        }
    }

    fn owner_digest(sec: &UciOrderedSection) -> String {
        let shown = UciDoc::show_section("snapshot", sec);
        sha256_hex(shown.as_bytes())
    }

    pub fn intact_snapshot() -> bool {
        let backup = resolve_path(BACKUP_DIR);
        let Ok(meta) = fs::symlink_metadata(&backup) else {
            return false;
        };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return false;
        }
        for name in BACKUP_FILES {
            let p = backup.join(name);
            let Ok(m) = fs::symlink_metadata(&p) else {
                return false;
            };
            if !m.is_file() || m.file_type().is_symlink() || m.len() == 0 {
                return false;
            }
        }
        let Ok(orig) = fs::read(backup.join("original")) else {
            return false;
        };
        let Ok(aps) = fs::read(backup.join("aps")) else {
            return false;
        };
        let Ok(enabled) = fs::read(backup.join("enabled")) else {
            return false;
        };
        let Ok(owner) = fs::read(backup.join("owner")) else {
            return false;
        };
        let Ok(manifest) = fs::read(backup.join("manifest")) else {
            return false;
        };
        let expected = format_sha256_manifest(&[
            ("original", &orig),
            ("aps", &aps),
            ("enabled", &enabled),
            ("owner", &owner),
        ]);
        manifest == expected.as_bytes()
    }

    fn valid_backup(&self, sec: &UciOrderedSection) -> bool {
        if !Self::intact_snapshot() {
            return false;
        }
        let backup = resolve_path(BACKUP_DIR);
        let Ok(stored_owner) = fs::read_to_string(backup.join("owner")) else {
            return false;
        };
        Self::owner_digest(sec) == stored_owner.trim()
    }

    fn save_backup(&mut self, candidate_sec: &UciOrderedSection) -> bool {
        let backup = resolve_path(BACKUP_DIR);
        if fs::symlink_metadata(&backup).is_ok() {
            return false;
        }
        let Some(cfg_dir) = backup.parent() else {
            return false;
        };
        let Ok(tmp_dir) = create_temp_dir(cfg_dir, ".zte-mlo-save.") else {
            return false;
        };

        let enabled_hex = format!("{}\n", sha256_hex(&self.candidate_bytes));
        let owner_hex = format!("{}\n", Self::owner_digest(candidate_sec));
        let manifest_str = format_sha256_manifest(&[
            ("original", &self.original_bytes),
            ("aps", &self.aps_bytes),
            ("enabled", enabled_hex.as_bytes()),
            ("owner", owner_hex.as_bytes()),
        ]);

        let ok = write_file_mode(&tmp_dir.join("original"), &self.original_bytes, 0o600).is_ok()
            && write_file_mode(&tmp_dir.join("aps"), &self.aps_bytes, 0o600).is_ok()
            && write_file_mode(&tmp_dir.join("enabled"), enabled_hex.as_bytes(), 0o600).is_ok()
            && write_file_mode(&tmp_dir.join("owner"), owner_hex.as_bytes(), 0o600).is_ok()
            && write_file_mode(&tmp_dir.join("manifest"), manifest_str.as_bytes(), 0o600).is_ok()
            && fs::create_dir(&backup).is_ok()
            && set_mode(&backup, 0o700).is_ok()
            && BACKUP_FILES
                .iter()
                .all(|f| fs::rename(tmp_dir.join(f), backup.join(f)).is_ok())
            && fs::remove_dir(&tmp_dir).is_ok();

        if ok {
            self.saved = true;
            self.saved_manifest = Some(manifest_str.into_bytes());
            return Self::intact_snapshot() && fs_sync();
        }
        let _ = fs::remove_dir_all(&tmp_dir);
        false
    }

    fn release_backup(&self) -> bool {
        if !Self::intact_snapshot() {
            return false;
        }
        let backup = resolve_path(BACKUP_DIR);
        let Some(ref expected_manifest) = self.saved_manifest else {
            return false;
        };
        if fs::read(backup.join("manifest")).ok().as_deref() != Some(expected_manifest.as_slice()) {
            return false;
        }
        if !fs_sync() {
            return false;
        }
        for name in BACKUP_FILES {
            if fs::remove_file(backup.join(name)).is_err() {
                return false;
            }
        }
        fs::remove_dir(&backup).is_ok()
    }

    fn allocate_addresses(&self) -> Option<[String; 3]> {
        let src_idx = self.plan.source_ap_idx?;
        let src_sec = &self.plan.snapshot_doc.sections[src_idx];

        // 1. Find seed MAC in exact precedence order.
        let mut seed: Option<String> = None;
        if let Some(m) = src_sec.get_option("macaddr") {
            seed = parse_valid_seed_mac(m);
        }
        if seed.is_none() {
            let mut candidates: Vec<PathBuf> = Vec::new();
            for phy in list_dir_prefixed("/sys/class/ieee80211", "phy") {
                candidates.push(phy.join("macaddress"));
            }
            for eth in list_dir_prefixed("/sys/class/net", "eth") {
                candidates.push(eth.join("address"));
            }
            for net in list_dir_prefixed("/sys/class/net", "") {
                candidates.push(net.join("address"));
            }
            for p in candidates {
                if let Ok(text) = fs::read_to_string(&p) {
                    for line in text.lines() {
                        if let Some(m) = parse_valid_seed_mac(line) {
                            seed = Some(m);
                            break;
                        }
                    }
                    if seed.is_some() {
                        break;
                    }
                }
            }
        }
        let seed = seed?;

        // 2. Collect all used MACs from snapshot UCI, sysfs net/ieee80211, and live `iw dev`.
        let mut used: HashSet<String> = HashSet::new();
        for sec in &self.plan.snapshot_doc.sections {
            for entry in &sec.entries {
                if matches!(
                    entry.key.as_str(),
                    "radio_macaddr" | "macaddr_base" | "macaddr" | "bssid"
                ) {
                    match &entry.value {
                        UciValue::Option(v) => extract_macs_into(v, &mut used),
                        UciValue::List(items) => {
                            for item in items {
                                extract_macs_into(item, &mut used);
                            }
                        }
                    }
                }
            }
        }
        for net in list_dir_prefixed("/sys/class/net", "") {
            if let Ok(t) = fs::read_to_string(net.join("address")) {
                extract_macs_into(&t, &mut used);
            }
        }
        for phy in list_dir_prefixed("/sys/class/ieee80211", "phy") {
            for fname in ["macaddress", "addresses"] {
                if let Ok(t) = fs::read_to_string(phy.join(fname)) {
                    extract_macs_into(&t, &mut used);
                }
            }
        }
        if let Some(iw_out) = run_cmd_stdout("iw", &["dev"]) {
            for line in iw_out.lines() {
                let mut toks = line.split_ascii_whitespace();
                let t1 = toks.next();
                let t2 = toks.next();
                if t1 == Some("addr") || (t1 == Some("-") && t2 == Some("link")) {
                    extract_macs_into(line, &mut used);
                }
            }
        }

        allocate_addresses_from_seed(OWNER, &seed, &used)
    }

    fn make_candidate(&mut self, target: u8) -> bool {
        if target == 1 {
            let Some([mld_addr, low_addr, high_addr]) = self.allocate_addresses() else {
                self.failure = "无法分配独立的 MLO 与链路地址，未更改配置".to_string();
                return false;
            };
            let (Some(low_idx), Some(src_idx)) = (self.plan.low_ap_idx, self.plan.source_ap_idx)
            else {
                return false;
            };
            let orig_ssid = self.plan.snapshot_doc.sections[src_idx]
                .get_option("ssid")
                .unwrap_or("")
                .to_string();
            let orig_key = self.plan.snapshot_doc.sections[src_idx]
                .get_option("key")
                .unwrap_or("")
                .to_string();

            // Preserve the two original AP blocks in their original file order.
            let mut aps_str = String::new();
            let mut ap_count = 0usize;
            for (idx, sec) in self.plan.snapshot_doc.sections.iter().enumerate() {
                if idx == low_idx || idx == src_idx {
                    if ap_count > 0 {
                        aps_str.push('\n');
                    }
                    aps_str.push_str(&UciDoc::export_section(sec));
                    ap_count += 1;
                }
            }
            if ap_count != 2 {
                return false;
            }
            self.aps_bytes = aps_str.into_bytes();

            // Build candidate document removing the 2 AP sections and appending zte_wifi7_mlo.
            let mut remaining = UciDoc::default();
            for (idx, sec) in self.plan.snapshot_doc.sections.iter().enumerate() {
                if idx != low_idx && idx != src_idx {
                    remaining.sections.push(sec.clone());
                }
            }
            let mut cand = remaining.export_all();
            let quoted_ssid = uci_quote(&orig_ssid);
            let quoted_key = uci_quote(&orig_key);

            cand.push_str(&format!(
                "\nconfig wifi-iface '{SECTION}'\n\
                 \toption zte_owner '{OWNER}'\n\
                 \toption ifname '{IFNAME}'\n\
                 \tlist device '{}'\n\
                 \tlist device '{}'\n\
                 \toption macaddr '{mld_addr}'\n\
                 \tlist radio_macaddr '{low_addr}'\n\
                 \tlist radio_macaddr '{high_addr}'\n\
                 \toption mode 'ap'\n\
                 \toption network 'lan'\n\
                 \toption mlo '1'\n\
                 \toption ssid {quoted_ssid}\n\
                 \toption encryption 'sae'\n\
                 \toption key {quoted_key}\n\
                 \toption ieee80211w '2'\n\
                 \toption ieee80211r '0'\n\
                 \toption gcmp256 '1'\n\
                 \toption sae_ext_key '1'\n\
                 \toption disabled '0'\n",
                self.plan.low_dev, self.plan.high_dev
            ));
            for (opt, val) in &self.plan.copy_opts {
                cand.push_str(&format!("\toption {opt} '{val}'\n"));
            }

            // Round-trip verify candidate UCI syntax and every critical field.
            let Ok(parsed_cand) = UciDoc::parse_strict(&cand) else {
                return false;
            };
            let Some(mlo_sec) = parsed_cand.section_by_name(SECTION) else {
                return false;
            };
            let expected_devs = format!("{} {}", self.plan.low_dev, self.plan.high_dev);
            let expected_rmacs = format!("{low_addr} {high_addr}");
            if mlo_sec.get_str_joined("device").as_deref() != Some(expected_devs.as_str())
                || mlo_sec.get_option("macaddr") != Some(mld_addr.as_str())
                || mlo_sec.get_str_joined("radio_macaddr").as_deref()
                    != Some(expected_rmacs.as_str())
                || mlo_sec.get_option("ssid") != Some(orig_ssid.as_str())
                || mlo_sec.get_option("key") != Some(orig_key.as_str())
            {
                return false;
            }

            self.candidate_bytes = cand.into_bytes();
            return self.save_backup(mlo_sec);
        }

        if self.state.legacy {
            let mut doc = self.plan.snapshot_doc.clone();
            doc.sections.retain(|s| s.name.as_deref() != Some(SECTION));
            let cand = doc.export_all();
            if UciDoc::parse_strict(&cand).is_err() {
                return false;
            }
            self.candidate_bytes = cand.into_bytes();
            return true;
        }

        // Non-legacy disable: verify backup integrity and ownership before restoring.
        let Some(cur_sec) = self.plan.snapshot_doc.section_by_name(SECTION).cloned() else {
            return false;
        };
        if !self.valid_backup(&cur_sec) {
            return false;
        }
        let backup = resolve_path(BACKUP_DIR);
        let Ok(manifest_bytes) = fs::read(backup.join("manifest")) else {
            return false;
        };
        self.saved_manifest = Some(manifest_bytes);

        let Ok(stored_enabled) = fs::read_to_string(backup.join("enabled")) else {
            return false;
        };
        let cur_hash = sha256_hex(&self.plan.snapshot_bytes);
        let cand_bytes = if cur_hash == stored_enabled.trim() {
            let Ok(orig) = fs::read(backup.join("original")) else {
                return false;
            };
            orig
        } else {
            // Preserve independent changes: delete managed section and append preserved APs.
            let mut doc = self.plan.snapshot_doc.clone();
            doc.sections.retain(|s| s.name.as_deref() != Some(SECTION));

            let Ok(aps_text) = fs::read_to_string(backup.join("aps")) else {
                return false;
            };
            let Ok(restored_doc) = UciDoc::parse_strict(&aps_text) else {
                return false;
            };
            for sec in restored_doc.sections_by_type("wifi-iface") {
                if let Some(ref name) = sec.name {
                    if doc.section_by_name(name).is_some() {
                        self.failure =
                            "原热点配置名称被其他接口占用，已保留当前配置及备份".to_string();
                        return false;
                    }
                }
            }
            let mut merged = doc.export_all();
            if !merged.is_empty() && !merged.ends_with('\n') {
                merged.push('\n');
            }
            if !merged.is_empty() {
                merged.push('\n');
            }
            merged.push_str(&aps_text);
            merged.into_bytes()
        };

        let Ok(cand_str) = std::str::from_utf8(&cand_bytes) else {
            return false;
        };
        let Ok(parsed) = UciDoc::parse_strict(cand_str) else {
            return false;
        };
        if parsed.section_by_name(SECTION).is_some() {
            return false;
        }
        self.candidate_bytes = cand_bytes;
        true
    }

    fn prepare_original_aps(&mut self) -> bool {
        if self.aps_bytes.is_empty() {
            let backup = resolve_path(BACKUP_DIR);
            let Ok(bytes) = fs::read(backup.join("aps")) else {
                return false;
            };
            self.aps_bytes = bytes;
        }
        let Ok(aps_str) = std::str::from_utf8(&self.aps_bytes) else {
            return false;
        };
        let Ok(aps_doc) = UciDoc::parse_strict(aps_str) else {
            return false;
        };
        let ifaces: Vec<&UciOrderedSection> = aps_doc.sections_by_type("wifi-iface").collect();
        if ifaces.len() < 2 {
            return false;
        }
        self.expect_2 = None;
        self.expect_5 = None;

        for sec in &ifaces[..2] {
            let Some(dev) = sec.get_option("device") else {
                return false;
            };
            let Some(dev_sec) = self.plan.snapshot_doc.section_by_id(dev) else {
                return false;
            };
            let Some(band) = dev_sec.get_option("band") else {
                return false;
            };
            let Some(ssid) = sec.get_option("ssid") else {
                return false;
            };
            let addr_raw = sec.get_option("macaddr").unwrap_or("");
            let addr_lower = if matches!(addr_raw, "" | "random" | "auto") {
                String::new()
            } else {
                addr_raw.to_ascii_lowercase()
            };
            let exp = ExpectedAp {
                ssid: ssid.to_string(),
                addr_lower,
            };
            match band {
                "2g" => self.expect_2 = Some(exp),
                "5g" => self.expect_5 = Some(exp),
                _ => return false,
            }
        }
        self.expect_2.is_some() && self.expect_5.is_some()
    }

    /// Verify both restored original APs are live and `state=ENABLED` on the right band/BSSID/SSID.
    pub fn original_aps_ready(&self, after_aps: &[(String, u8)]) -> bool {
        // Keep release verification marker live against LTO + strip.
        let _ = std::hint::black_box(b"zte-wifi7-v2 original_aps_ready");
        let mut seen2 = false;
        let mut seen5 = false;

        for (dev, band) in after_aps {
            let exp = match *band {
                2 => self.expect_2.as_ref(),
                5 => self.expect_5.as_ref(),
                _ => continue,
            };
            let Some(exp) = exp else { continue };
            let Some(status) = run_cmd_stdout("hostapd_cli", &["-i", dev, "status"]) else {
                continue;
            };
            if check_hostapd_original_ap(&status, dev, *band, &exp.ssid, &exp.addr_lower) {
                if *band == 2 {
                    seen2 = true;
                } else {
                    seen5 = true;
                }
            }
        }
        seen2 && seen5
    }

    fn check_running(&mut self, target: u8, expected_cfg: &[u8]) -> bool {
        let cfg = resolve_path(CFG_PATH);
        let mld_net = resolve_path(&format!("/sys/class/net/{IFNAME}"));
        for _ in 0..150 {
            if fs::read(&cfg).ok().as_deref() != Some(expected_cfg) {
                return false;
            }
            let after = current_existing_aps();
            if target == 1 {
                self.state.managed = true;
                self.state.configured = true;
                self.refresh_runtime();
                if self.state.active && (self.state.legacy || after.is_empty()) {
                    return true;
                }
            } else if !iw_dev_info_ok(IFNAME) && !mld_net.exists() {
                if self.state.legacy {
                    if self.before_aps == after {
                        return true;
                    }
                } else if self.original_aps_ready(&after) {
                    return true;
                }
            }
            poll_sleep_tick();
        }
        false
    }

    /// Execute the full atomic apply + verify + rollback lifecycle (called inside background worker
    /// or directly in synchronous unit tests).
    pub fn run_apply(&mut self, target: u8, previous: u8) {
        self.failure = "无线配置准备失败，未应用变更".to_string();

        if !command_exists("iw") || !command_exists("wifi") || !command_exists("hostapd_cli") {
            self.failure = "缺少无线状态或重载工具，未应用配置".to_string();
            self.finish(previous);
            return;
        }

        self.before_aps = current_existing_aps();
        if target == 1 {
            let has2 = self.before_aps.iter().any(|(_, b)| *b == 2);
            let has5 = self.before_aps.iter().any(|(_, b)| *b == 5);
            if self.before_aps.len() != 2 || !has2 || !has5 {
                self.failure = "请先确认现有 2.4 GHz 和 5 GHz 热点均在运行".to_string();
                self.finish(previous);
                return;
            }
        }

        self.original_bytes = self.plan.snapshot_bytes.clone();
        if !self.make_candidate(target) {
            self.finish(previous);
            return;
        }
        if !self.state.legacy && !self.prepare_original_aps() {
            self.failure = "原热点快照与射频配置不匹配，未应用变更".to_string();
            self.finish(previous);
            return;
        }
        if has_staged_uci() || !install_cfg_atomic(&self.candidate_bytes, &self.original_bytes) {
            self.failure = "检测到暂存或并发变更，未应用无线配置".to_string();
            self.finish(previous);
            return;
        }
        self.changed = true;

        if run_cmd_status_code("wifi", &["reload"]) != 0 {
            self.finish(previous);
            return;
        }

        let cfg = resolve_path(CFG_PATH);
        let cand_clone = self.candidate_bytes.clone();
        if !self.check_running(target, &cand_clone)
            || fs::read(&cfg).ok().as_deref() != Some(cand_clone.as_slice())
        {
            // Never interrupt a partially restored AP pair or restart DFS CAC on timeout.
            if target == 0 && !iw_dev_info_ok(IFNAME) {
                self.changed = false;
                self.failure =
                    "未确认原热点全部恢复，已保留当前配置。请通过有线连接核对两个频段的 hostapd 状态。"
                        .to_string();
            }
            self.finish(previous);
            return;
        }

        self.changed = false;
        self.failure.clear();
        if target == 0 && !self.state.legacy && !self.release_backup() {
            self.failure = "已恢复原热点，快照未完全清理，请检查快照目录".to_string();
        }
        self.finish(previous);
    }

    fn finish(&mut self, previous: u8) {
        let cfg = resolve_path(CFG_PATH);
        if self.changed {
            if install_cfg_atomic(&self.original_bytes, &self.candidate_bytes) {
                self.changed = false;
                let orig_clone = self.original_bytes.clone();
                if run_cmd_status_code("wifi", &["reload"]) == 0
                    && self.check_running(previous, &orig_clone)
                    && fs::read(&cfg).ok().as_deref() == Some(orig_clone.as_slice())
                {
                    self.failure = "未确认无线变更生效，已恢复原配置".to_string();
                } else {
                    self.failure =
                        "已恢复原配置，但无线运行状态尚未恢复，请通过有线连接检查".to_string();
                }
            } else {
                self.failure =
                    "无线配置被并发修改或恢复失败，未覆盖新配置，请人工检查".to_string();
            }
        }

        if self.saved
            && !self.changed
            && !self.failure.is_empty()
            && fs::read(&cfg).ok().as_deref() == Some(self.original_bytes.as_slice())
            && !self.release_backup()
        {
            self.failure = "已保留原配置，恢复快照发生变化，请检查快照目录".to_string();
        }

        let state_dir = resolve_path(STATE_DIR);
        let _ = fs::create_dir_all(&state_dir);
        let res_new = state_dir.join("result.new");
        let res_final = state_dir.join("result");
        if fs::write(&res_new, format!("{}\n", self.failure)).is_ok() {
            let _ = fs::rename(&res_new, &res_final);
        }
    }
}

fn is_single_line_option(sec: &UciOrderedSection, key: &str) -> bool {
    match sec.get_entry(key) {
        Some(UciValue::Option(s)) => !s.contains('\n'),
        _ => false,
    }
}

fn ubus_has_mld_set() -> bool {
    run_cmd_stdout("ubus", &["-v", "list", "hostapd"])
        .map(|s| s.contains("\"mld_set\""))
        .unwrap_or(false)
}

fn iw_dev_info_ok(ifname: &str) -> bool {
    run_cmd_status_code("iw", &["dev", ifname, "info"]) == 0
}

fn hostapd_link_enabled(ifname: &str, link_id: &str) -> bool {
    run_cmd_stdout("hostapd_cli", &["-i", ifname, "-l", link_id, "status"])
        .map(|s| s.lines().any(|l| l == "state=ENABLED"))
        .unwrap_or(false)
}

fn current_existing_aps() -> Vec<(String, u8)> {
    run_cmd_stdout("iw", &["dev"])
        .map(|s| parse_existing_aps(&s, IFNAME))
        .unwrap_or_default()
}

pub fn has_staged_uci() -> bool {
    // 1. /tmp/.uci/*
    if dir_has_nonempty_file(&resolve_path("/tmp/.uci")) {
        return true;
    }
    // 2. /var/run/rpcd/uci-*/*
    for d in list_dir_prefixed("/var/run/rpcd", "uci-") {
        if dir_has_nonempty_file(&d) {
            return true;
        }
    }
    // 3. /var/run/rpcd/snapshot-files/*
    if dir_has_nonempty_file(&resolve_path("/var/run/rpcd/snapshot-files")) {
        return true;
    }
    // 4. /var/run/uci/wireless
    let uci_w = resolve_path("/var/run/uci/wireless");
    if let Ok(m) = fs::metadata(&uci_w) {
        if m.is_file() && m.len() > 0 {
            return true;
        }
    }
    false
}

fn dir_has_nonempty_file(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    for entry in rd.flatten() {
        if let Ok(meta) = fs::metadata(entry.path()) {
            if meta.is_file() && meta.len() > 0 {
                return true;
            }
        }
    }
    false
}

fn install_cfg_atomic(new_bytes: &[u8], expected_current: &[u8]) -> bool {
    let cfg = resolve_path(CFG_PATH);
    let Some(dir) = cfg.parent() else {
        return false;
    };
    let Ok((tmp, mut f)) = create_temp_file(dir, ".zte-wifi7.", 0o600) else {
        return false;
    };
    let ok = f.write_all(new_bytes).is_ok()
        && f.flush().is_ok()
        && {
            drop(f);
            fs::read(&cfg).ok().as_deref() == Some(expected_current)
        }
        && fs::rename(&tmp, &cfg).is_ok();
    if !ok {
        let _ = fs::remove_file(&tmp);
    }
    ok
}

fn poll_sleep_tick() {
    if let Ok(ms_str) = std::env::var("ZTE_WIFI7_POLL_MS") {
        if let Ok(ms) = ms_str.parse::<u64>() {
            if ms > 0 {
                std::thread::sleep(Duration::from_millis(ms));
            }
            return;
        }
    }
    if has_sysroot() && command_exists("sleep") {
        let _ = run_cmd_status_code("sleep", &["1"]);
        return;
    }
    std::thread::sleep(Duration::from_secs(1));
}
