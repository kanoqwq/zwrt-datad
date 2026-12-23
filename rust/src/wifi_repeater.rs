//! Concurrent STA + AP Wi-Fi Repeater engine for Qualcomm SDX65 / U50 Pro & Linux devices.
//!
//! Creates a dedicated managed STA virtual interface (`zwrt_sta0`) on the existing
//! wireless phy without touching the OEM AP (`wlan0` / `hostapd`), connects to an
//! upstream Wi-Fi network via `wpa_supplicant` + `udhcpc`, and routes LAN client
//! traffic (`bridge0`) through a dedicated policy routing table (`108`) + NAT chain
//! (`ZWRT_REPEATER_NAT`) while keeping the cellular `main` table intact for instant
//! automatic failover.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const STA_IFACE: &str = "zwrt_sta0";
const LAN_BRIDGE: &str = "bridge0";
const ROUTE_TABLE: &str = "108";
const RULE_PREF_LAN: &str = "100";
const RULE_PREF_CELL_DNS: &str = "102";
const RULE_PREF_STA_SUBNET: &str = "105";
const RULE_PREF_SPLIT: &str = "108";
const RULE_PREF_BRIDGE: &str = "110";
const RULE_PREF_LOCAL: &str = "115";
const CELLULAR_RESOLV_PATH: &str = "/tmp/resolv.conf-ppp";
const NAT_CHAIN: &str = "ZWRT_REPEATER_NAT";
const FWD_CHAIN: &str = "ZWRT_REPEATER_FWD";
const NAT6_CHAIN: &str = "ZWRT_REPEATER_NAT6";
const FWD6_CHAIN: &str = "ZWRT_REPEATER_FWD6";
const RAW6_CHAIN: &str = "ZWRT_REPEATER_RAW6";
const MSS6_CHAIN: &str = "ZWRT_REPEATER_MSS6";
const V6_CHAIN: &str = "ZWRT_REPEATER_V6";
const MANGLE_CHAIN: &str = "ZWRT_REPEATER_MARK";
const SPLIT_FWMARK: &str = "0x40000/0x40000";
const MODE_ALL_EXCEPT_CELLULAR: &str = "all_except_cellular";
const MODE_ONLY_SELECTED_REPEATER: &str = "only_selected_repeater";
const MAX_SPLIT_CLIENTS: usize = 32;

const WPA_CONF_PATH: &str = "/tmp/zwrt-repeater-wpa.conf";
const WPA_CTRL_DIR: &str = "/tmp/zwrt-repeater-wpa-ctrl";
const WPA_PID_PATH: &str = "/tmp/zwrt-repeater-wpa.pid";
const UDHCPC_SCRIPT_PATH: &str = "/tmp/zwrt-repeater-udhcpc.sh";
const UDHCPC_PID_PATH: &str = "/tmp/zwrt-repeater-udhcpc.pid";
const LEASE_ENV_PATH: &str = "/tmp/zwrt-repeater-lease.env";
const DNSMASQ_DNS_CONF: &str = "/tmp/dnsmasq.d/zwrt-repeater-dns.conf";
const CONFIG_FILE: &str = "wifi-repeater.json";
const MAX_SAVED_NETWORKS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedNetwork {
    pub ssid: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub bssid: String,
    #[serde(default = "default_security")]
    pub security: String,
    #[serde(default)]
    pub last_used_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientRule {
    pub mac: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub ssid: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub bssid: String,
    #[serde(default = "default_security")]
    pub security: String,
    #[serde(default = "default_true")]
    pub auto_failover: bool,
    #[serde(default = "default_true")]
    pub block_cellular_ipv6: bool,
    #[serde(default = "default_true")]
    pub ipv6_enabled: bool,
    #[serde(default = "default_route_mode")]
    pub route_mode: String,
    #[serde(default)]
    pub split_clients: Vec<ClientRule>,
    #[serde(default)]
    pub saved_networks: Vec<SavedNetwork>,
}

fn default_security() -> String {
    "auto".to_owned()
}

fn default_route_mode() -> String {
    MODE_ALL_EXCEPT_CELLULAR.to_owned()
}

fn default_true() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            ssid: String::new(),
            password: String::new(),
            bssid: String::new(),
            security: default_security(),
            auto_failover: true,
            block_cellular_ipv6: true,
            ipv6_enabled: true,
            route_mode: default_route_mode(),
            split_clients: Vec::new(),
            saved_networks: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct UpdateInput {
    pub enabled: Option<bool>,
    pub ssid: Option<String>,
    pub password: Option<String>,
    pub clear_password: Option<bool>,
    pub bssid: Option<String>,
    pub security: Option<String>,
    pub auto_failover: Option<bool>,
    pub block_cellular_ipv6: Option<bool>,
    pub ipv6_enabled: Option<bool>,
    pub route_mode: Option<String>,
    pub split_clients: Option<Vec<ClientRule>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScannedNetwork {
    pub ssid: String,
    pub bssid: String,
    pub freq_mhz: u32,
    pub channel: u32,
    pub band: String,
    pub signal_dbm: i32,
    pub security: String,
    pub security_label: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct LeaseInfo {
    pub ip: String,
    pub subnet: String,
    pub prefix: u8,
    pub gateway: String,
    pub dns: Vec<String>,
    pub lease_secs: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct LinkInfo {
    pub connected: bool,
    pub ssid: String,
    pub bssid: String,
    pub freq_mhz: Option<u32>,
    pub channel: Option<u32>,
    pub band: String,
    pub signal_dbm: Option<i32>,
    pub tx_bitrate: String,
    pub rx_bitrate: String,
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn find_bin(names: &[&str]) -> Option<String> {
    for &p in names {
        if Path::new(p).is_file() {
            return Some(p.to_owned());
        }
    }
    None
}

fn iw_bin() -> Option<String> {
    find_bin(&["/usr/sbin/iw", "/sbin/iw", "/usr/bin/iw"])
}

fn wpa_supplicant_bin() -> Option<String> {
    find_bin(&["/usr/sbin/wpa_supplicant", "/sbin/wpa_supplicant", "/usr/bin/wpa_supplicant"])
}

fn wpa_cli_bin() -> Option<String> {
    find_bin(&["/usr/sbin/wpa_cli", "/sbin/wpa_cli", "/usr/bin/wpa_cli"])
}

fn hostapd_cli_bin() -> Option<String> {
    find_bin(&[
        "/usr/sbin/hostapd_cli",
        "/sbin/hostapd_cli",
        "/usr/bin/hostapd_cli",
    ])
}

fn udhcpc_bin() -> Option<String> {
    find_bin(&["/sbin/udhcpc", "/usr/sbin/udhcpc", "/bin/udhcpc"])
}

fn ip_bin() -> String {
    find_bin(&["/sbin/ip", "/usr/sbin/ip", "/bin/ip"]).unwrap_or_else(|| "ip".to_owned())
}

fn iptables_bin() -> String {
    find_bin(&["/usr/sbin/iptables", "/sbin/iptables"]).unwrap_or_else(|| "iptables".to_owned())
}

fn ip6tables_bin() -> String {
    find_bin(&["/usr/sbin/ip6tables", "/sbin/ip6tables"]).unwrap_or_else(|| "ip6tables".to_owned())
}

pub fn discover_phy() -> Option<String> {
    for iface in ["wlan0", "wlan1", "wlan2"] {
        let p = format!("/sys/class/net/{iface}/phy80211/name");
        if let Ok(name) = fs::read_to_string(&p) {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    if let Ok(rd) = fs::read_dir("/sys/class/ieee80211") {
        let mut phys: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        phys.sort();
        if let Some(first) = phys.into_iter().next() {
            return Some(first);
        }
    }
    None
}

pub fn is_available() -> bool {
    discover_phy().is_some()
        && iw_bin().is_some()
        && wpa_supplicant_bin().is_some()
        && udhcpc_bin().is_some()
}

fn run_cmd(bin: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .map_err(|e| format!("exec {bin} failed: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        Err(format!("{bin} {:?} failed: {detail}", args))
    }
}

fn run_cmd_ignore(bin: &str, args: &[&str]) {
    let _ = Command::new(bin).args(args).output();
}

/// The OEM cellular watchdog does not know about our Wi-Fi upstream. Disable its
/// trigger on repeater start (including boot adoption), and enable it on explicit
/// repeater shutdown. Do not save to flash or change it during temporary reconnects.
/// OEM configuration failures are logged, never allowed to abort repeater operations.
fn set_oem_datastall_monitor(enabled: bool) {
    let bin =
        std::env::var("ZWRT_DATAD_U50_CFG_BIN").unwrap_or_else(|_| "/usr/bin/cfg".to_owned());
    if !Path::new(&bin).is_file() {
        return;
    }
    set_oem_datastall_monitor_best_effort(&bin, enabled);
}

fn set_oem_datastall_monitor_best_effort(bin: &str, enabled: bool) {
    if let Err(err) = set_oem_datastall_monitor_with_cfg(bin, enabled) {
        let target = if enabled { 1 } else { 0 };
        eprintln!("Wi-Fi repeater: setting OEM datastall monitor to {target} failed (continuing): {err}");
    }
}

fn set_oem_datastall_monitor_with_cfg(bin: &str, enabled: bool) -> Result<(), String> {
    const KEY: &str = "zte_dst_datastall_monitor_switch";
    let current = run_cmd(bin, &["get", KEY])?;
    // Do not create an unsupported OEM key. Explicit shutdown always writes 1,
    // including when it is already 1; startup avoids rewriting an existing 0.
    if !matches!(current.trim(), "0" | "1") || (!enabled && current.trim() == "0") {
        return Ok(());
    }
    let target = if enabled { "1" } else { "0" };
    run_cmd(bin, &["set", &format!("{KEY}={target}")])?;
    if run_cmd(bin, &["get", KEY])?.trim() != target {
        return Err(format!("failed to set {KEY}={target}: readback mismatch"));
    }
    Ok(())
}

pub fn freq_to_band_channel(freq: u32) -> (&'static str, u32) {
    match freq {
        2412..=2472 => ("2.4G", (freq - 2407) / 5),
        2484 => ("2.4G", 14),
        5160..=5885 => ("5G", (freq - 5000) / 5),
        5955..=7115 => ("6G", (freq - 5950) / 5),
        _ => ("", 0),
    }
}

/// Decode `iw` escaped UTF-8 SSID strings (e.g. `\xe4\xb8\xad\xe6\x96\x87` -> `中文`).
pub fn unescape_iw_ssid(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() && bytes[i + 1] == b'x' {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 2]), hex_nibble(bytes[i + 3])) {
                out.push((hi << 4) | lo);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn parse_iw_scan(raw: &str) -> Vec<ScannedNetwork> {
    struct Entry {
        bssid: String,
        ssid: String,
        freq: u32,
        signal: i32,
        privacy: bool,
        has_wpa: bool,
        has_rsn: bool,
        has_sae: bool,
        has_psk: bool,
    }

    let mut entries: Vec<Entry> = Vec::new();
    let mut cur: Option<Entry> = None;
    let mut in_rsn = false;

    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("BSS ") {
            if let Some(e) = cur.take() {
                entries.push(e);
            }
            let bssid = rest
                .split(['(', ' ', '\t'])
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            cur = Some(Entry {
                bssid,
                ssid: String::new(),
                freq: 0,
                signal: -100,
                privacy: false,
                has_wpa: false,
                has_rsn: false,
                has_sae: false,
                has_psk: false,
            });
            in_rsn = false;
            continue;
        }
        let Some(ref mut e) = cur else {
            continue;
        };
        let t = line.trim();
        if !line.starts_with("\t\t") {
            in_rsn = false;
        }
        if let Some(v) = t.strip_prefix("freq:") {
            e.freq = v
                .trim()
                .split('.')
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
        } else if let Some(v) = t.strip_prefix("signal:") {
            if let Some(num) = v.split_whitespace().next() {
                if let Ok(f) = num.parse::<f32>() {
                    e.signal = f.round() as i32;
                }
            }
        } else if let Some(v) = t.strip_prefix("SSID:") {
            let trimmed = v.strip_prefix(' ').unwrap_or(v);
            e.ssid = unescape_iw_ssid(trimmed);
        } else if t.starts_with("capability:") && t.contains("Privacy") {
            e.privacy = true;
        } else if t.starts_with("RSN:") {
            e.has_rsn = true;
            in_rsn = true;
        } else if t.starts_with("WPA:") {
            e.has_wpa = true;
        } else if in_rsn && t.contains("Authentication suites:") {
            if t.contains("SAE") {
                e.has_sae = true;
            }
            if t.contains("PSK") {
                e.has_psk = true;
            }
        }
    }
    if let Some(e) = cur.take() {
        entries.push(e);
    }

    // Deduplicate by (ssid, band) keeping strongest RSSI, skip hidden/empty SSIDs.
    let mut best: HashMap<(String, String), ScannedNetwork> = HashMap::new();
    for e in entries {
        if e.ssid.is_empty() || e.ssid.chars().all(|c| c == '\0') {
            continue;
        }
        let (band, channel) = freq_to_band_channel(e.freq);
        let (security, security_label) = if e.has_sae && e.has_psk {
            ("auto", "WPA2/WPA3")
        } else if e.has_sae {
            ("wpa3", "WPA3")
        } else if e.has_rsn {
            ("wpa2", "WPA2")
        } else if e.has_wpa {
            ("wpa2", "WPA")
        } else if e.privacy {
            ("wpa2", "加密")
        } else {
            ("open", "开放")
        };
        let item = ScannedNetwork {
            ssid: e.ssid.clone(),
            bssid: e.bssid,
            freq_mhz: e.freq,
            channel,
            band: band.to_owned(),
            signal_dbm: e.signal,
            security: security.to_owned(),
            security_label: security_label.to_owned(),
        };
        let key = (e.ssid, band.to_owned());
        match best.get(&key) {
            Some(prev) if prev.signal_dbm >= item.signal_dbm => {}
            _ => {
                best.insert(key, item);
            }
        }
    }

    let mut list: Vec<ScannedNetwork> = best.into_values().collect();
    list.sort_by(|a, b| {
        b.signal_dbm
            .cmp(&a.signal_dbm)
            .then_with(|| a.ssid.cmp(&b.ssid))
    });
    list
}

pub fn parse_iw_link(raw: &str) -> LinkInfo {
    let mut info = LinkInfo::default();
    if raw.contains("Not connected") {
        return info;
    }
    for line in raw.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Connected to ") {
            info.connected = true;
            info.bssid = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
        } else if let Some(v) = t.strip_prefix("SSID:") {
            info.ssid = unescape_iw_ssid(v.strip_prefix(' ').unwrap_or(v));
        } else if let Some(v) = t.strip_prefix("freq:") {
            if let Ok(f) = v.trim().parse::<u32>() {
                let (band, ch) = freq_to_band_channel(f);
                info.freq_mhz = Some(f);
                info.channel = if ch > 0 { Some(ch) } else { None };
                info.band = band.to_owned();
            }
        } else if let Some(v) = t.strip_prefix("signal:") {
            info.signal_dbm = v.split_whitespace().next().and_then(|s| s.parse().ok());
        } else if let Some(v) = t.strip_prefix("tx bitrate:") {
            info.tx_bitrate = v.trim().to_owned();
        } else if let Some(v) = t.strip_prefix("rx bitrate:") {
            info.rx_bitrate = v.trim().to_owned();
        }
    }
    info
}

pub fn parse_wpa_status(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in raw.lines() {
        if let Some((k, v)) = line.split_once('=') {
            map.insert(k.trim().to_owned(), v.trim().to_owned());
        }
    }
    map
}

fn netmask_to_prefix(mask: &str) -> Option<u8> {
    if let Ok(p) = mask.trim().parse::<u8>() {
        if p <= 32 {
            return Some(p);
        }
    }
    let ip: Ipv4Addr = mask.trim().parse().ok()?;
    let bits = u32::from(ip);
    let ones = bits.leading_ones() as u8;
    let reconstructed = if ones == 0 { 0 } else { !0u32 << (32 - ones) };
    if bits == reconstructed {
        Some(ones)
    } else {
        None
    }
}

pub fn ipv4_network(ip: Ipv4Addr, prefix: u8) -> Ipv4Addr {
    let mask = if prefix == 0 {
        0
    } else {
        !0u32 << (32 - prefix.min(32))
    };
    Ipv4Addr::from(u32::from(ip) & mask)
}

pub fn subnets_overlap(a_ip: Ipv4Addr, a_prefix: u8, b_ip: Ipv4Addr, b_prefix: u8) -> bool {
    let min_p = a_prefix.min(b_prefix);
    ipv4_network(a_ip, min_p) == ipv4_network(b_ip, min_p)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn escape_wpa_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' => {}
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

pub fn render_wpa_conf(cfg: &Config) -> Result<String, String> {
    if cfg.ssid.trim().is_empty() {
        return Err("SSID 不能为空".into());
    }
    if cfg.ssid.len() > 32 {
        return Err("SSID 长度不能超过 32 字节".into());
    }
    let sec = cfg.security.as_str();
    let is_open = sec == "open" || (sec == "auto" && cfg.password.is_empty());
    if !is_open {
        let len = cfg.password.len();
        let is_hex64 = len == 64 && cfg.password.bytes().all(|b| b.is_ascii_hexdigit());
        if !(8..=63).contains(&len) && !is_hex64 {
            return Err("Wi-Fi 密码长度需为 8~63 个字符".into());
        }
    }
    let bssid = cfg.bssid.trim().to_ascii_lowercase();
    if !bssid.is_empty() && !is_valid_mac(&bssid) {
        return Err("BSSID 格式无效（应为 aa:bb:cc:dd:ee:ff）".into());
    }

    let mut conf = format!(
        "ctrl_interface={WPA_CTRL_DIR}\nupdate_config=0\nap_scan=1\nautoscan=exponential:5:60\nsae_pwe=2\n\nnetwork={{\n"
    );
    // Hex-encoded SSID handles Chinese UTF-8, spaces, and quotes with zero ambiguity.
    conf.push_str(&format!("    ssid={}\n", hex_encode(cfg.ssid.as_bytes())));
    conf.push_str("    scan_ssid=1\n");
    if !bssid.is_empty() {
        conf.push_str(&format!("    bssid={bssid}\n"));
    }
    if is_open {
        conf.push_str("    key_mgmt=NONE\n");
    } else {
        match sec {
            "wpa2" => {
                conf.push_str("    key_mgmt=WPA-PSK\n");
                conf.push_str("    ieee80211w=1\n");
            }
            "wpa3" => {
                conf.push_str("    key_mgmt=SAE\n");
                conf.push_str("    ieee80211w=2\n");
            }
            _ => {
                conf.push_str("    key_mgmt=WPA-PSK SAE\n");
                conf.push_str("    ieee80211w=1\n");
            }
        }
        let is_hex64 = cfg.password.len() == 64
            && cfg.password.bytes().all(|b| b.is_ascii_hexdigit())
            && sec == "wpa2";
        if is_hex64 {
            conf.push_str(&format!("    psk={}\n", cfg.password));
        } else {
            conf.push_str(&format!("    psk={}\n", escape_wpa_quoted(&cfg.password)));
        }
    }
    conf.push_str("}\n");
    Ok(conf)
}

fn is_valid_mac(s: &str) -> bool {
    let parts: Vec<&str> = s.split(':').collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn normalize_mac(raw: &str) -> Option<String> {
    let cleaned = raw.trim().replace('-', ":").to_ascii_lowercase();
    if is_valid_mac(&cleaned) {
        Some(cleaned)
    } else {
        None
    }
}

pub fn sanitize_split_clients(list: Vec<ClientRule>) -> Result<Vec<ClientRule>, String> {
    if list.len() > MAX_SPLIT_CLIENTS {
        return Err(format!("设备分流规则最多支持 {MAX_SPLIT_CLIENTS} 台设备"));
    }
    let mut out: Vec<ClientRule> = Vec::with_capacity(list.len());
    for item in list {
        let mac = normalize_mac(&item.mac)
            .ok_or_else(|| format!("无效的设备 MAC 地址：{}", item.mac.trim()))?;
        let name: String = item.name.trim().chars().take(40).collect();
        if let Some(existing) = out.iter_mut().find(|c| c.mac == mac) {
            if !name.is_empty() {
                existing.name = name;
            }
        } else {
            out.push(ClientRule { mac, name });
        }
    }
    Ok(out)
}

fn read_pid(path: &str) -> Option<u32> {
    let pid = fs::read_to_string(path).ok()?.trim().parse::<u32>().ok()?;
    if pid > 1 && Path::new(&format!("/proc/{pid}")).exists() {
        Some(pid)
    } else {
        None
    }
}

fn kill_pidfile(path: &str) {
    if let Some(pid) = read_pid(path) {
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < deadline {
            if !Path::new(&format!("/proc/{pid}")).exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        if Path::new(&format!("/proc/{pid}")).exists() {
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
    let _ = fs::remove_file(path);
}

fn iface_is_up(iface: &str) -> bool {
    fs::read_to_string(format!("/sys/class/net/{iface}/flags"))
        .ok()
        .and_then(|s| u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok())
        .map(|flags| (flags & 0x1) != 0)
        .unwrap_or(false)
}

/// Wait until ZTE OEM has brought up the LAN bridge IP and primary AP interface
/// so we never race with OEM `wlan.ko` / `hostapd` initialization during cold boot.
fn is_boot_ready() -> bool {
    if read_bridge_ipv4().is_none() {
        return false;
    }
    if Path::new("/sys/class/net/wlan0").exists() && !iface_is_up("wlan0") {
        return false;
    }
    true
}

fn sta_exists() -> bool {
    Path::new(&format!("/sys/class/net/{STA_IFACE}")).exists()
}

/// Switch Qualcomm WLAN subsystem SSR restart_level (`RELATED` while repeater is active
/// so any QCA6390 firmware hiccup does a ~2s WLAN-only recovery instead of rebooting the
/// entire U50 Pro; restore `SYSTEM` when repeater is explicitly disabled).
fn set_wlan_ssr_level(level: &str) {
    let Ok(rd) = fs::read_dir("/sys/bus/msm_subsys/devices") else {
        return;
    };
    for entry in rd.flatten() {
        let dir = entry.path();
        if fs::read_to_string(dir.join("name"))
            .map(|s| s.trim() == "wlan")
            .unwrap_or(false)
        {
            let target = dir.join("restart_level");
            let cur = fs::read_to_string(&target).unwrap_or_default();
            if cur.trim() != level {
                let _ = fs::write(&target, level.as_bytes());
            }
            break;
        }
    }
}

fn disable_sta_power_save() {
    if let Some(iw) = iw_bin() {
        run_cmd_ignore(&iw, &["dev", STA_IFACE, "set", "power_save", "off"]);
    }
}

/// On Qualcomm QCA6390 (`qcacld-3.0`), a local 5GHz AP running at 160 MHz
/// (ch 36–64, center 5250 MHz) or on a DFS radar channel (52–144) causes
/// `if_mgr_validate_candidate` to reject STA associations on any other 5GHz
/// channel (`Concurrency not allowed for this channel`).
///
/// Stepping that local AP down to a non-DFS 80 MHz channel via CSA
/// (`hostapd_cli chan_switch`) unblocks STA association while preserving
/// existing AP clients; once the STA connects, `qcacld-3.0` (`gWlanMccToSccSwitchMode=3`)
/// automatically CSA-moves the local AP to match the upstream channel and
/// bandwidth (including 160 MHz SCC when the upstream AP supports 160 MHz).
pub fn plan_5g_ap_non_dfs_csa(status_raw: &str) -> Option<Vec<String>> {
    let map = parse_wpa_status(status_raw);
    if map.get("state").map(String::as_str) != Some("ENABLED") {
        return None;
    }
    let freq: u32 = map.get("freq")?.parse().ok()?;
    if !(5000..5900).contains(&freq) {
        return None;
    }
    let vht_w: u32 = map
        .get("vht_oper_chwidth")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let he_w: u32 = map
        .get("he_oper_chwidth")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let is_160 = vht_w == 2 || he_w == 2;
    let is_dfs = (5250..=5730).contains(&freq);
    if !is_160 && !is_dfs {
        return None;
    }
    let (target_freq, sec_off, center1) = match freq {
        5180 => ("5180", "1", "5210"),
        5200 => ("5200", "-1", "5210"),
        5220 => ("5220", "1", "5210"),
        5240 => ("5240", "-1", "5210"),
        5745 => ("5745", "1", "5775"),
        5765 => ("5765", "-1", "5775"),
        5785 => ("5785", "1", "5775"),
        5805 => ("5805", "-1", "5775"),
        // DFS channel (52–144) or narrow/edge channel: move to safe UNII-1 ch 36 @ 80 MHz
        _ => ("5180", "1", "5210"),
    };
    let mut args = vec![
        "5".to_owned(),
        target_freq.to_owned(),
        format!("sec_channel_offset={sec_off}"),
        format!("center_freq1={center1}"),
        "bandwidth=80".to_owned(),
    ];
    if map.get("ieee80211ac").map(String::as_str) == Some("1") {
        args.push("vht".to_owned());
    }
    if map.get("ieee80211ax").map(String::as_str) == Some("1") {
        args.push("he".to_owned());
    }
    Some(args)
}

fn relax_5g_ap_for_concurrency() -> bool {
    let Some(cli) = hostapd_cli_bin() else {
        return false;
    };
    const HOSTAPD_DIR: &str = "/var/run/hostapd";
    let Ok(rd) = fs::read_dir(HOSTAPD_DIR) else {
        return false;
    };
    let mut relaxed = false;
    for entry in rd.flatten() {
        let Ok(iface) = entry.file_name().into_string() else {
            continue;
        };
        if !iface.starts_with("wlan") {
            continue;
        }
        let Ok(status) = run_cmd(&cli, &["-p", HOSTAPD_DIR, "-i", &iface, "status"]) else {
            continue;
        };
        if let Some(csa_args) = plan_5g_ap_non_dfs_csa(&status) {
            let mut full_args: Vec<&str> = vec!["-p", HOSTAPD_DIR, "-i", &iface, "chan_switch"];
            full_args.extend(csa_args.iter().map(String::as_str));
            if run_cmd(&cli, &full_args).is_ok() {
                relaxed = true;
            }
        }
    }
    if relaxed {
        // Wait for the 5-beacon CSA countdown (~500 ms) so SAP leaves DFS/160 MHz before STA connects.
        std::thread::sleep(Duration::from_millis(650));
    }
    relaxed
}

fn kick_wpa_retry() {
    if let Some(cli) = wpa_cli_bin() {
        run_cmd_ignore(&cli, &["-p", WPA_CTRL_DIR, "-i", STA_IFACE, "bssid_ignore", "clear"]);
        run_cmd_ignore(&cli, &["-p", WPA_CTRL_DIR, "-i", STA_IFACE, "blacklist", "clear"]);
        run_cmd_ignore(&cli, &["-p", WPA_CTRL_DIR, "-i", STA_IFACE, "select_network", "0"]);
    }
}

fn enable_sta_ipv6(enabled: bool, kick_rs: bool) {
    if !sta_exists() {
        return;
    }
    let base = format!("/proc/sys/net/ipv6/conf/{STA_IFACE}");
    if !enabled {
        let _ = fs::write(format!("{base}/accept_ra"), b"0\n");
        let ip = ip_bin();
        run_cmd_ignore(&ip, &["-6", "addr", "flush", "dev", STA_IFACE, "scope", "global"]);
        return;
    }
    let _ = fs::write(format!("{base}/accept_ra"), b"2\n");
    let _ = fs::write(format!("{base}/accept_ra_defrtr"), b"1\n");
    let _ = fs::write(format!("{base}/accept_ra_pinfo"), b"1\n");
    let _ = fs::write(format!("{base}/autoconf"), b"1\n");
    if kick_rs {
        let _ = fs::write(format!("{base}/disable_ipv6"), b"1\n");
        let _ = fs::write(format!("{base}/disable_ipv6"), b"0\n");
    }
}

fn ensure_sta_iface() -> Result<(), String> {
    let ip = ip_bin();
    if !sta_exists() {
        let phy = discover_phy().ok_or_else(|| "未检测到无线网卡 phy".to_owned())?;
        let iw = iw_bin().ok_or_else(|| "未找到 iw 工具".to_owned())?;
        run_cmd(&iw, &["phy", &phy, "interface", "add", STA_IFACE, "type", "managed"])?;
    }
    let base = format!("/proc/sys/net/ipv6/conf/{STA_IFACE}");
    let _ = fs::write(format!("{base}/accept_ra"), b"2\n");
    let _ = fs::write(format!("{base}/accept_ra_defrtr"), b"1\n");
    let _ = fs::write(format!("{base}/accept_ra_pinfo"), b"1\n");
    let _ = fs::write(format!("{base}/autoconf"), b"1\n");
    run_cmd(&ip, &["link", "set", STA_IFACE, "up"])?;
    disable_sta_power_save();
    crate::u50_sys::apply_u50_wifi_qdisc_guards();
    Ok(())
}

fn remove_sta_iface() {
    if sta_exists() {
        let ip = ip_bin();
        run_cmd_ignore(&ip, &["link", "set", STA_IFACE, "down"]);
        // Allow Qualcomm wlan_ipa_uc_offload GSI rings to unmap cleanly before vdev deletion.
        std::thread::sleep(Duration::from_millis(150));
        if let Some(iw) = iw_bin() {
            run_cmd_ignore(&iw, &["dev", STA_IFACE, "del"]);
        }
    }
}

fn write_udhcpc_script() -> Result<(), String> {
    let script = format!(
        r#"#!/bin/sh
case "$1" in
  deconfig)
    ip -4 addr flush dev "$interface" 2>/dev/null
    rm -f {LEASE_ENV_PATH}
    ;;
  bound|renew)
    MASK="${{subnet:-255.255.255.0}}"
    GW="$(echo "$router" | awk '{{print $1}}')"
    ip -4 addr flush dev "$interface" 2>/dev/null
    ip addr add "$ip/$MASK" dev "$interface" 2>/dev/null
    if [ -n "$GW" ]; then
      ip route replace default via "$GW" dev "$interface" table {ROUTE_TABLE} 2>/dev/null
    fi
    cat > {LEASE_ENV_PATH}.tmp <<EOF
ip=$ip
subnet=$MASK
router=$GW
dns=$dns
lease=$lease
EOF
    mv {LEASE_ENV_PATH}.tmp {LEASE_ENV_PATH}
    ;;
esac
exit 0
"#
    );
    fs::write(UDHCPC_SCRIPT_PATH, script.as_bytes())
        .map_err(|e| format!("write udhcpc script failed: {e}"))?;
    #[cfg(unix)]
    let _ = fs::set_permissions(UDHCPC_SCRIPT_PATH, fs::Permissions::from_mode(0o755));
    Ok(())
}

fn read_lease_env() -> Option<LeaseInfo> {
    let text = fs::read_to_string(LEASE_ENV_PATH).ok()?;
    let mut map = HashMap::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            map.insert(k.trim().to_owned(), v.trim().to_owned());
        }
    }
    let ip = map.get("ip")?.clone();
    if ip.parse::<Ipv4Addr>().is_err() {
        return None;
    }
    let subnet = map
        .get("subnet")
        .cloned()
        .unwrap_or_else(|| "255.255.255.0".to_owned());
    let prefix = netmask_to_prefix(&subnet).unwrap_or(24);
    let gateway = map.get("router").cloned().unwrap_or_default();
    let dns: Vec<String> = map
        .get("dns")
        .map(|s| {
            s.split_whitespace()
                .filter(|d| d.parse::<Ipv4Addr>().is_ok())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let lease_secs = map.get("lease").and_then(|s| s.parse::<u64>().ok());
    Some(LeaseInfo {
        ip,
        subnet,
        prefix,
        gateway,
        dns,
        lease_secs,
    })
}

fn read_bridge_ipv4() -> Option<(Ipv4Addr, u8)> {
    let ip = ip_bin();
    let out = run_cmd(&ip, &["-4", "-o", "addr", "show", "dev", LAN_BRIDGE]).ok()?;
    for tok in out.split_whitespace() {
        if let Some((addr, pfx)) = tok.split_once('/') {
            if let (Ok(v4), Ok(p)) = (addr.parse::<Ipv4Addr>(), pfx.parse::<u8>()) {
                if p <= 32 {
                    return Some((v4, p));
                }
            }
        }
    }
    None
}

fn read_sta_ipv4() -> Option<(Ipv4Addr, u8)> {
    let ip = ip_bin();
    let out = run_cmd(&ip, &["-4", "-o", "addr", "show", "dev", STA_IFACE]).ok()?;
    for tok in out.split_whitespace() {
        if let Some((addr, pfx)) = tok.split_once('/') {
            if let (Ok(v4), Ok(p)) = (addr.parse::<Ipv4Addr>(), pfx.parse::<u8>()) {
                if p <= 32 {
                    return Some((v4, p));
                }
            }
        }
    }
    None
}

fn parse_sta_ipv6_addr(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("inet6 ") {
            if rest.contains("tentative") || rest.contains("deprecated") {
                continue;
            }
            if let Some(cidr) = rest.split_whitespace().next() {
                let addr = cidr.split('/').next().unwrap_or("");
                if !addr.is_empty() && !addr.starts_with("fe80:") && !addr.starts_with("::1") {
                    return Some(addr.to_owned());
                }
            }
        }
    }
    None
}

fn parse_sta_ipv6_gw(output: &str) -> Option<String> {
    for line in output.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.first() == Some(&"default") {
            if parts.get(1) == Some(&"via") {
                if let Some(gw) = parts.get(2) {
                    if !gw.is_empty() {
                        return Some((*gw).to_owned());
                    }
                }
            }
        }
    }
    None
}

fn read_sta_ipv6() -> (Option<String>, Option<String>) {
    if !sta_exists() {
        return (None, None);
    }
    let ip = ip_bin();
    let addr = run_cmd(&ip, &["-6", "addr", "show", "dev", STA_IFACE, "scope", "global"])
        .ok()
        .and_then(|s| parse_sta_ipv6_addr(&s));
    let gw = run_cmd(&ip, &["-6", "route", "show", "dev", STA_IFACE])
        .ok()
        .and_then(|s| parse_sta_ipv6_gw(&s));
    (addr, gw)
}

fn read_lan_ipv6_prefixes() -> Vec<String> {
    let ip = ip_bin();
    let mut out = Vec::new();
    let Ok(raw) = run_cmd(&ip, &["-6", "route", "show", "dev", LAN_BRIDGE]) else {
        return out;
    };
    for line in raw.lines() {
        let Some(pfx) = line.split_whitespace().next() else {
            continue;
        };
        if pfx == "default"
            || pfx.starts_with("fe80:")
            || pfx.starts_with("ff00:")
            || pfx == "::1"
        {
            continue;
        }
        if pfx.contains(':') && !out.iter().any(|x| x == pfx) {
            out.push(pfx.to_owned());
        }
    }
    out.sort();
    out
}

fn clear_ipv6_policy_rules_only() {
    let ip = ip_bin();
    for pref in [RULE_PREF_LAN, RULE_PREF_SPLIT, RULE_PREF_BRIDGE, RULE_PREF_LOCAL] {
        for _ in 0..8 {
            if Command::new(&ip)
                .args(["-6", "rule", "del", "pref", pref])
                .output()
                .map(|o| !o.status.success())
                .unwrap_or(true)
            {
                break;
            }
        }
    }
}

fn clear_ipv6_nat66_routing() {
    let ip = ip_bin();
    clear_ipv6_policy_rules_only();
    run_cmd_ignore(&ip, &["-6", "route", "flush", "table", ROUTE_TABLE]);

    let ip6t = ip6tables_bin();
    run_cmd_ignore(&ip6t, &["-t", "raw", "-D", "PREROUTING", "-j", RAW6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-t", "raw", "-F", RAW6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-t", "raw", "-X", RAW6_CHAIN]);

    run_cmd_ignore(&ip6t, &["-t", "mangle", "-D", "PREROUTING", "-j", MANGLE_CHAIN]);
    run_cmd_ignore(&ip6t, &["-t", "mangle", "-F", MANGLE_CHAIN]);
    run_cmd_ignore(&ip6t, &["-t", "mangle", "-X", MANGLE_CHAIN]);

    run_cmd_ignore(&ip6t, &["-t", "mangle", "-D", "FORWARD", "-j", MSS6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-t", "mangle", "-F", MSS6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-t", "mangle", "-X", MSS6_CHAIN]);

    run_cmd_ignore(&ip6t, &["-t", "nat", "-D", "POSTROUTING", "-j", NAT6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-t", "nat", "-F", NAT6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-t", "nat", "-X", NAT6_CHAIN]);

    run_cmd_ignore(&ip6t, &["-D", "FORWARD", "-j", FWD6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-F", FWD6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-X", FWD6_CHAIN]);
}

fn install_ipv6_mangle_split_marks(split_macs: &[String]) {
    let ip6t = ip6tables_bin();
    if split_macs.is_empty() {
        run_cmd_ignore(&ip6t, &["-t", "mangle", "-D", "PREROUTING", "-j", MANGLE_CHAIN]);
        run_cmd_ignore(&ip6t, &["-t", "mangle", "-F", MANGLE_CHAIN]);
        run_cmd_ignore(&ip6t, &["-t", "mangle", "-X", MANGLE_CHAIN]);
        return;
    }
    run_cmd_ignore(&ip6t, &["-t", "mangle", "-N", MANGLE_CHAIN]);
    run_cmd_ignore(&ip6t, &["-t", "mangle", "-F", MANGLE_CHAIN]);
    for mac in split_macs {
        run_cmd_ignore(
            &ip6t,
            &[
                "-t",
                "mangle",
                "-A",
                MANGLE_CHAIN,
                "-i",
                LAN_BRIDGE,
                "-m",
                "mac",
                "--mac-source",
                mac,
                "-j",
                "MARK",
                "--set-xmark",
                SPLIT_FWMARK,
            ],
        );
    }
    if Command::new(&ip6t)
        .args(["-t", "mangle", "-C", "PREROUTING", "-j", MANGLE_CHAIN])
        .output()
        .map(|o| !o.status.success())
        .unwrap_or(true)
    {
        run_cmd_ignore(
            &ip6t,
            &["-t", "mangle", "-I", "PREROUTING", "1", "-j", MANGLE_CHAIN],
        );
    }
}

fn install_ipv6_nat66_routing(
    v6_gw: &str,
    lan_prefixes: &[String],
    route_mode: &str,
    split_macs: &[String],
) {
    let ip = ip_bin();
    let ip6t = ip6tables_bin();
    let only_selected = route_mode == MODE_ONLY_SELECTED_REPEATER;

    // In whitelist mode with no selected repeater clients, keep native cellular IPv6 untouched.
    if only_selected && split_macs.is_empty() {
        clear_ipv6_nat66_routing();
        return;
    }

    run_cmd_ignore(&ip, &["-6", "route", "flush", "table", ROUTE_TABLE]);
    for pfx in lan_prefixes {
        run_cmd_ignore(
            &ip,
            &["-6", "route", "replace", pfx, "dev", LAN_BRIDGE, "table", ROUTE_TABLE],
        );
    }
    run_cmd_ignore(
        &ip,
        &[
            "-6",
            "route",
            "replace",
            "default",
            "via",
            v6_gw,
            "dev",
            STA_IFACE,
            "table",
            ROUTE_TABLE,
        ],
    );

    install_ipv6_mangle_split_marks(split_macs);

    // Prevent Qualcomm shortcut_fe_cm (which looks up IPv6 dest_dev via main/from-all
    // without iif/mark) from hijacking native cellular-routed clients onto zwrt_sta0:
    // mark cellular-routed IPv6 traffic NOTRACK in raw PREROUTING while keeping repeater
    // NAT66 clients tracked so SFE accelerates them onto zwrt_sta0 via pref 115.
    let need_raw_notrack = only_selected || !split_macs.is_empty();
    if need_raw_notrack {
        run_cmd_ignore(&ip6t, &["-t", "raw", "-N", RAW6_CHAIN]);
        run_cmd_ignore(&ip6t, &["-t", "raw", "-F", RAW6_CHAIN]);
        if only_selected {
            for mac in split_macs {
                run_cmd_ignore(
                    &ip6t,
                    &[
                        "-t",
                        "raw",
                        "-A",
                        RAW6_CHAIN,
                        "-i",
                        LAN_BRIDGE,
                        "-m",
                        "mac",
                        "--mac-source",
                        mac,
                        "-j",
                        "RETURN",
                    ],
                );
            }
            run_cmd_ignore(
                &ip6t,
                &["-t", "raw", "-A", RAW6_CHAIN, "-i", LAN_BRIDGE, "-j", "NOTRACK"],
            );
        } else {
            for mac in split_macs {
                run_cmd_ignore(
                    &ip6t,
                    &[
                        "-t",
                        "raw",
                        "-A",
                        RAW6_CHAIN,
                        "-i",
                        LAN_BRIDGE,
                        "-m",
                        "mac",
                        "--mac-source",
                        mac,
                        "-j",
                        "NOTRACK",
                    ],
                );
            }
        }
        run_cmd_ignore(
            &ip6t,
            &["-t", "raw", "-A", RAW6_CHAIN, "-i", "rmnet_data+", "-j", "NOTRACK"],
        );
        if Command::new(&ip6t)
            .args(["-t", "raw", "-C", "PREROUTING", "-j", RAW6_CHAIN])
            .output()
            .map(|o| !o.status.success())
            .unwrap_or(true)
        {
            run_cmd_ignore(
                &ip6t,
                &["-t", "raw", "-I", "PREROUTING", "1", "-j", RAW6_CHAIN],
            );
        }
    } else {
        run_cmd_ignore(&ip6t, &["-t", "raw", "-D", "PREROUTING", "-j", RAW6_CHAIN]);
        run_cmd_ignore(&ip6t, &["-t", "raw", "-F", RAW6_CHAIN]);
        run_cmd_ignore(&ip6t, &["-t", "raw", "-X", RAW6_CHAIN]);
    }

    clear_ipv6_policy_rules_only();
    for pfx in lan_prefixes {
        run_cmd_ignore(
            &ip,
            &["-6", "rule", "add", "pref", RULE_PREF_LAN, "to", pfx, "lookup", "main"],
        );
    }
    if only_selected {
        run_cmd_ignore(
            &ip,
            &[
                "-6",
                "rule",
                "add",
                "pref",
                RULE_PREF_SPLIT,
                "iif",
                LAN_BRIDGE,
                "fwmark",
                SPLIT_FWMARK,
                "lookup",
                ROUTE_TABLE,
            ],
        );
        run_cmd_ignore(
            &ip,
            &[
                "-6",
                "rule",
                "add",
                "pref",
                RULE_PREF_BRIDGE,
                "iif",
                LAN_BRIDGE,
                "lookup",
                "main",
            ],
        );
    } else {
        if !split_macs.is_empty() {
            run_cmd_ignore(
                &ip,
                &[
                    "-6",
                    "rule",
                    "add",
                    "pref",
                    RULE_PREF_SPLIT,
                    "iif",
                    LAN_BRIDGE,
                    "fwmark",
                    SPLIT_FWMARK,
                    "lookup",
                    "main",
                ],
            );
        }
        run_cmd_ignore(
            &ip,
            &[
                "-6",
                "rule",
                "add",
                "pref",
                RULE_PREF_BRIDGE,
                "iif",
                LAN_BRIDGE,
                "lookup",
                ROUTE_TABLE,
            ],
        );
    }
    // Required so Qualcomm SFE IPv6 (`sfe_cm_find_dev_and_mac_addr`) resolves
    // `dest_dev = zwrt_sta0` instead of `rmnet_data0` for accelerated NAT66 flows.
    run_cmd_ignore(
        &ip,
        &["-6", "rule", "add", "pref", RULE_PREF_LOCAL, "from", "all", "lookup", ROUTE_TABLE],
    );

    // Clamp IPv6 TCP MSS in mangle FORWARD (both SYN and SYN-ACK, before filter ACCEPT)
    run_cmd_ignore(&ip6t, &["-t", "mangle", "-N", MSS6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-t", "mangle", "-F", MSS6_CHAIN]);
    run_cmd_ignore(
        &ip6t,
        &[
            "-t",
            "mangle",
            "-A",
            MSS6_CHAIN,
            "-o",
            STA_IFACE,
            "-p",
            "tcp",
            "--tcp-flags",
            "SYN,RST",
            "SYN",
            "-j",
            "TCPMSS",
            "--clamp-mss-to-pmtu",
        ],
    );
    run_cmd_ignore(
        &ip6t,
        &[
            "-t",
            "mangle",
            "-A",
            MSS6_CHAIN,
            "-i",
            STA_IFACE,
            "-p",
            "tcp",
            "--tcp-flags",
            "SYN,RST",
            "SYN",
            "-j",
            "TCPMSS",
            "--clamp-mss-to-pmtu",
        ],
    );
    if Command::new(&ip6t)
        .args(["-t", "mangle", "-C", "FORWARD", "-j", MSS6_CHAIN])
        .output()
        .map(|o| !o.status.success())
        .unwrap_or(true)
    {
        run_cmd_ignore(
            &ip6t,
            &["-t", "mangle", "-I", "FORWARD", "1", "-j", MSS6_CHAIN],
        );
    }

    // NAT66 masquerade on zwrt_sta0
    run_cmd_ignore(&ip6t, &["-t", "nat", "-N", NAT6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-t", "nat", "-F", NAT6_CHAIN]);
    run_cmd_ignore(
        &ip6t,
        &["-t", "nat", "-A", NAT6_CHAIN, "-o", STA_IFACE, "-j", "MASQUERADE"],
    );
    if Command::new(&ip6t)
        .args(["-t", "nat", "-C", "POSTROUTING", "-j", NAT6_CHAIN])
        .output()
        .map(|o| !o.status.success())
        .unwrap_or(true)
    {
        run_cmd_ignore(
            &ip6t,
            &["-t", "nat", "-I", "POSTROUTING", "1", "-j", NAT6_CHAIN],
        );
    }

    // IPv6 FORWARD accept (appended AFTER ZWRT_ADBLOCK_FWD)
    run_cmd_ignore(&ip6t, &["-N", FWD6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-F", FWD6_CHAIN]);
    run_cmd_ignore(
        &ip6t,
        &[
            "-A",
            FWD6_CHAIN,
            "-i",
            LAN_BRIDGE,
            "-o",
            STA_IFACE,
            "-j",
            "ACCEPT",
        ],
    );
    run_cmd_ignore(
        &ip6t,
        &[
            "-A",
            FWD6_CHAIN,
            "-i",
            STA_IFACE,
            "-o",
            LAN_BRIDGE,
            "-m",
            "conntrack",
            "--ctstate",
            "RELATED,ESTABLISHED",
            "-j",
            "ACCEPT",
        ],
    );
    run_cmd_ignore(&ip6t, &["-D", "FORWARD", "-j", FWD6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-A", "FORWARD", "-j", FWD6_CHAIN]);
}

fn clear_policy_routes() {
    let ip = ip_bin();
    for pref in [
        RULE_PREF_LAN,
        RULE_PREF_CELL_DNS,
        RULE_PREF_STA_SUBNET,
        RULE_PREF_SPLIT,
        RULE_PREF_BRIDGE,
        RULE_PREF_LOCAL,
    ] {
        // Delete any matching rule at this priority (up to 8 iterations for idempotency)
        for _ in 0..8 {
            if Command::new(&ip)
                .args(["rule", "del", "pref", pref])
                .output()
                .map(|o| !o.status.success())
                .unwrap_or(true)
            {
                break;
            }
        }
    }
    run_cmd_ignore(&ip, &["route", "flush", "table", ROUTE_TABLE]);
    clear_ipv6_policy_rules_only();
    run_cmd_ignore(&ip, &["-6", "route", "flush", "table", ROUTE_TABLE]);
}

fn clear_firewall_rules() {
    let ipt = iptables_bin();
    run_cmd_ignore(&ipt, &["-t", "mangle", "-D", "PREROUTING", "-j", MANGLE_CHAIN]);
    run_cmd_ignore(&ipt, &["-t", "mangle", "-F", MANGLE_CHAIN]);
    run_cmd_ignore(&ipt, &["-t", "mangle", "-X", MANGLE_CHAIN]);

    run_cmd_ignore(&ipt, &["-t", "nat", "-D", "POSTROUTING", "-j", NAT_CHAIN]);
    run_cmd_ignore(&ipt, &["-t", "nat", "-F", NAT_CHAIN]);
    run_cmd_ignore(&ipt, &["-t", "nat", "-X", NAT_CHAIN]);

    run_cmd_ignore(&ipt, &["-D", "FORWARD", "-j", FWD_CHAIN]);
    run_cmd_ignore(&ipt, &["-F", FWD_CHAIN]);
    run_cmd_ignore(&ipt, &["-X", FWD_CHAIN]);

    let ip6t = ip6tables_bin();
    run_cmd_ignore(&ip6t, &["-D", "FORWARD", "-j", V6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-F", V6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-X", V6_CHAIN]);
    clear_ipv6_nat66_routing();
}

fn install_mangle_split_marks(split_macs: &[String]) {
    let ipt = iptables_bin();
    if split_macs.is_empty() {
        run_cmd_ignore(&ipt, &["-t", "mangle", "-D", "PREROUTING", "-j", MANGLE_CHAIN]);
        run_cmd_ignore(&ipt, &["-t", "mangle", "-F", MANGLE_CHAIN]);
        run_cmd_ignore(&ipt, &["-t", "mangle", "-X", MANGLE_CHAIN]);
        return;
    }
    run_cmd_ignore(&ipt, &["-t", "mangle", "-N", MANGLE_CHAIN]);
    run_cmd_ignore(&ipt, &["-t", "mangle", "-F", MANGLE_CHAIN]);
    for mac in split_macs {
        run_cmd_ignore(
            &ipt,
            &[
                "-t",
                "mangle",
                "-A",
                MANGLE_CHAIN,
                "-i",
                LAN_BRIDGE,
                "-m",
                "mac",
                "--mac-source",
                mac,
                "-j",
                "MARK",
                "--set-xmark",
                SPLIT_FWMARK,
            ],
        );
    }
    if Command::new(&ipt)
        .args(["-t", "mangle", "-C", "PREROUTING", "-j", MANGLE_CHAIN])
        .output()
        .map(|o| !o.status.success())
        .unwrap_or(true)
    {
        run_cmd_ignore(
            &ipt,
            &["-t", "mangle", "-I", "PREROUTING", "1", "-j", MANGLE_CHAIN],
        );
    }
}

fn install_firewall_rules(block_v6: bool, route_mode: &str, split_macs: &[String]) {
    install_mangle_split_marks(split_macs);

    let ipt = iptables_bin();
    // NAT masquerade on zwrt_sta0
    run_cmd_ignore(&ipt, &["-t", "nat", "-N", NAT_CHAIN]);
    run_cmd_ignore(&ipt, &["-t", "nat", "-F", NAT_CHAIN]);
    run_cmd_ignore(
        &ipt,
        &["-t", "nat", "-A", NAT_CHAIN, "-o", STA_IFACE, "-j", "MASQUERADE"],
    );
    if Command::new(&ipt)
        .args(["-t", "nat", "-C", "POSTROUTING", "-j", NAT_CHAIN])
        .output()
        .map(|o| !o.status.success())
        .unwrap_or(true)
    {
        run_cmd_ignore(
            &ipt,
            &["-t", "nat", "-I", "POSTROUTING", "1", "-j", NAT_CHAIN],
        );
    }

    // FORWARD MSS clamp + accept (appended AFTER ZWRT_ADBLOCK_FWD so DoT/DoH/DoQ
    // ad-block rules remain enforced while Wi-Fi repeater is active).
    run_cmd_ignore(&ipt, &["-N", FWD_CHAIN]);
    run_cmd_ignore(&ipt, &["-F", FWD_CHAIN]);
    run_cmd_ignore(
        &ipt,
        &[
            "-A",
            FWD_CHAIN,
            "-o",
            STA_IFACE,
            "-p",
            "tcp",
            "--tcp-flags",
            "SYN,RST",
            "SYN",
            "-j",
            "TCPMSS",
            "--clamp-mss-to-pmtu",
        ],
    );
    run_cmd_ignore(
        &ipt,
        &[
            "-A",
            FWD_CHAIN,
            "-i",
            LAN_BRIDGE,
            "-o",
            STA_IFACE,
            "-j",
            "ACCEPT",
        ],
    );
    run_cmd_ignore(
        &ipt,
        &[
            "-A",
            FWD_CHAIN,
            "-i",
            STA_IFACE,
            "-o",
            LAN_BRIDGE,
            "-m",
            "conntrack",
            "--ctstate",
            "RELATED,ESTABLISHED",
            "-j",
            "ACCEPT",
        ],
    );
    // Remove any legacy jump at position 1 and ensure it lives after ZWRT_ADBLOCK_FWD.
    run_cmd_ignore(&ipt, &["-D", "FORWARD", "-j", FWD_CHAIN]);
    run_cmd_ignore(&ipt, &["-A", "FORWARD", "-j", FWD_CHAIN]);

    install_v6_guard(block_v6, route_mode, split_macs);
}

fn install_v6_guard(block_v6: bool, route_mode: &str, split_macs: &[String]) {
    // Optional IPv6 cellular leak guard aligned with per-client split routing
    let ip6t = ip6tables_bin();
    let only_selected = route_mode == MODE_ONLY_SELECTED_REPEATER;
    if !block_v6 || (only_selected && split_macs.is_empty()) {
        run_cmd_ignore(&ip6t, &["-D", "FORWARD", "-j", V6_CHAIN]);
        run_cmd_ignore(&ip6t, &["-F", V6_CHAIN]);
        run_cmd_ignore(&ip6t, &["-X", V6_CHAIN]);
        return;
    }
    run_cmd_ignore(&ip6t, &["-N", V6_CHAIN]);
    run_cmd_ignore(&ip6t, &["-F", V6_CHAIN]);
    if only_selected {
        // Only selected repeater clients have cellular IPv6 dropped; default 5G clients keep 5G IPv6.
        for mac in split_macs {
            run_cmd_ignore(
                &ip6t,
                &[
                    "-A",
                    V6_CHAIN,
                    "-i",
                    LAN_BRIDGE,
                    "-m",
                    "mac",
                    "--mac-source",
                    mac,
                    "-o",
                    "rmnet_data+",
                    "-j",
                    "DROP",
                ],
            );
        }
    } else {
        // Clients explicitly pinned to 5G bypass the IPv6 cellular drop so they enjoy full 5G IPv4 + IPv6.
        for mac in split_macs {
            run_cmd_ignore(
                &ip6t,
                &[
                    "-A",
                    V6_CHAIN,
                    "-i",
                    LAN_BRIDGE,
                    "-m",
                    "mac",
                    "--mac-source",
                    mac,
                    "-j",
                    "RETURN",
                ],
            );
        }
        run_cmd_ignore(
            &ip6t,
            &[
                "-A",
                V6_CHAIN,
                "-i",
                LAN_BRIDGE,
                "-o",
                "rmnet_data+",
                "-j",
                "DROP",
            ],
        );
    }
    if Command::new(&ip6t)
        .args(["-C", "FORWARD", "-j", V6_CHAIN])
        .output()
        .map(|o| !o.status.success())
        .unwrap_or(true)
    {
        run_cmd_ignore(&ip6t, &["-I", "FORWARD", "1", "-j", V6_CHAIN]);
    }
}

fn sync_dnsmasq_upstream(dns_servers: Option<&[String]>) {
    let desired = match dns_servers {
        Some(list) if !list.is_empty() => {
            let mut body = String::from("# Managed by zwrt-datad Wi-Fi Repeater\nno-resolv\n");
            for d in list.iter().take(4) {
                body.push_str(&format!("server={d}\n"));
            }
            Some(body)
        }
        _ => None,
    };
    let current = fs::read_to_string(DNSMASQ_DNS_CONF).ok();
    if current == desired {
        if desired.is_some() && !crate::adblock::dnsmasq_conf_dir_active() {
            let _ = crate::adblock::reload_dnsmasq_conf();
        }
        return;
    }
    match desired {
        Some(content) => {
            if !crate::adblock::dnsmasq_supported() {
                return;
            }
            if crate::adblock::ensure_dnsmasq_conf_dir().is_err() {
                return;
            }
            if fs::write(DNSMASQ_DNS_CONF, content.as_bytes()).is_ok() {
                let _ = crate::adblock::reload_dnsmasq_conf();
            }
        }
        None => {
            if Path::new(DNSMASQ_DNS_CONF).exists() {
                let _ = fs::remove_file(DNSMASQ_DNS_CONF);
                let _ = crate::adblock::reload_dnsmasq_conf();
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AppliedRoute {
    lan_cidr: String,
    sta_cidr: String,
    src_ip: String,
    gateway: String,
    block_v6: bool,
    route_mode: String,
    split_macs: Vec<String>,
    cell_dns: Vec<String>,
    v6_gw: Option<String>,
    lan_v6_prefixes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AppliedMode {
    None,
    Routing(AppliedRoute),
    Holdoff {
        lan_cidr: String,
        block_v6: bool,
        route_mode: String,
        split_macs: Vec<String>,
    },
}

fn routing_intact(mode: &AppliedMode) -> bool {
    let ip = ip_bin();
    let ipt = iptables_bin();
    match mode {
        AppliedMode::None => true,
        AppliedMode::Routing(r) => {
            let only_selected = r.route_mode == MODE_ONLY_SELECTED_REPEATER;
            let has_rule = if only_selected {
                if r.split_macs.is_empty() {
                    run_cmd(&ip, &["rule", "show", "pref", RULE_PREF_STA_SUBNET])
                        .map(|s| s.contains("lookup 108"))
                        .unwrap_or(false)
                } else {
                    run_cmd(&ip, &["rule", "show", "pref", RULE_PREF_SPLIT])
                        .map(|s| s.contains("lookup 108"))
                        .unwrap_or(false)
                }
            } else {
                run_cmd(&ip, &["rule", "show", "pref", RULE_PREF_BRIDGE])
                    .map(|s| s.contains("lookup 108"))
                    .unwrap_or(false)
            };
            if !has_rule {
                return false;
            }
            if !only_selected && !r.cell_dns.is_empty() {
                let has_cell_dns_rule = run_cmd(&ip, &["rule", "show", "pref", RULE_PREF_CELL_DNS])
                    .map(|s| s.contains("lookup main"))
                    .unwrap_or(false);
                if !has_cell_dns_rule {
                    return false;
                }
            }
            if !r.split_macs.is_empty() {
                let has_mangle = Command::new(&ipt)
                    .args(["-t", "mangle", "-C", "PREROUTING", "-j", MANGLE_CHAIN])
                    .output()
                    .map(|o| o.status.success())
                    .unwrap_or(false);
                if !has_mangle {
                    return false;
                }
            }
            let has_route = run_cmd(&ip, &["route", "show", "table", ROUTE_TABLE])
                .map(|s| s.contains(&format!("default via {}", r.gateway)))
                .unwrap_or(false);
            if !has_route {
                return false;
            }
            if !Command::new(&ipt)
                .args(["-t", "nat", "-C", "POSTROUTING", "-j", NAT_CHAIN])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
            {
                return false;
            }
            if let Some(ref gw6) = r.v6_gw {
                if !only_selected || !r.split_macs.is_empty() {
                    let ip6t = ip6tables_bin();
                    let v6_rule_ok = run_cmd(&ip, &["-6", "rule", "show", "pref", RULE_PREF_LOCAL])
                        .map(|s| s.contains("lookup 108"))
                        .unwrap_or(false);
                    let v6_route_ok = run_cmd(&ip, &["-6", "route", "show", "table", ROUTE_TABLE])
                        .map(|s| s.contains(&format!("default via {gw6}")))
                        .unwrap_or(false);
                    let nat6_ok = Command::new(&ip6t)
                        .args(["-t", "nat", "-C", "POSTROUTING", "-j", NAT6_CHAIN])
                        .output()
                        .map(|o| o.status.success())
                        .unwrap_or(false);
                    if !v6_rule_ok || !v6_route_ok || !nat6_ok {
                        return false;
                    }
                }
            }
            true
        }
        AppliedMode::Holdoff {
            route_mode,
            split_macs,
            ..
        } => {
            let pref = if route_mode == MODE_ONLY_SELECTED_REPEATER {
                RULE_PREF_SPLIT
            } else {
                RULE_PREF_BRIDGE
            };
            let has_rule = run_cmd(&ip, &["rule", "show", "pref", pref])
                .map(|s| s.contains("lookup 108"))
                .unwrap_or(false);
            let has_bh = run_cmd(&ip, &["route", "show", "table", ROUTE_TABLE])
                .map(|s| s.contains("blackhole"))
                .unwrap_or(false);
            let mangle_ok = split_macs.is_empty()
                || Command::new(&ipt)
                    .args(["-t", "mangle", "-C", "PREROUTING", "-j", MANGLE_CHAIN])
                    .output()
                    .map(|o| o.status.success())
                    .unwrap_or(false);
            has_rule && has_bh && mangle_ok
        }
    }
}

pub struct Store {
    config_path: PathBuf,
    config: Config,
    routing_active: bool,
    applied_mode: AppliedMode,
    last_dhcp_kick: Option<Instant>,
    last_v6_rs_kick: Option<Instant>,
    last_ap_relax: Option<Instant>,
    subnet_conflict: Option<String>,
    last_error: Option<String>,
    last_scan: Vec<ScannedNetwork>,
    last_scan_at: Option<u64>,
}

impl Store {
    pub fn load(data_dir: &Path) -> Self {
        let config_path = data_dir.join(CONFIG_FILE);
        let config = fs::read_to_string(&config_path)
            .ok()
            .and_then(|txt| serde_json::from_str::<Config>(&txt).ok())
            .unwrap_or_default();
        Self {
            config_path,
            config,
            routing_active: false,
            applied_mode: AppliedMode::None,
            last_dhcp_kick: None,
            last_v6_rs_kick: None,
            last_ap_relax: None,
            subnet_conflict: None,
            last_error: None,
            last_scan: Vec::new(),
            last_scan_at: None,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    pub fn is_routing_active(&self) -> bool {
        self.routing_active
    }

    fn save_config(&self) -> Result<(), String> {
        if let Some(parent) = self.config_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create config dir failed: {e}"))?;
        }
        let body = serde_json::to_string_pretty(&self.config)
            .map_err(|e| format!("serialize repeater config failed: {e}"))?;
        let tmp = self.config_path.with_extension("json.tmp");
        fs::write(&tmp, body.as_bytes()).map_err(|e| format!("write temp config failed: {e}"))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        fs::rename(&tmp, &self.config_path)
            .map_err(|e| format!("commit repeater config failed: {e}"))?;
        Ok(())
    }

    fn remember_saved_network(&mut self, ssid: &str, password: &str, bssid: &str, security: &str) {
        if ssid.is_empty() {
            return;
        }
        let now = now_epoch();
        if let Some(existing) = self.config.saved_networks.iter_mut().find(|n| n.ssid == ssid) {
            existing.password = password.to_owned();
            existing.bssid = bssid.to_owned();
            existing.security = security.to_owned();
            existing.last_used_at = now;
        } else {
            self.config.saved_networks.push(SavedNetwork {
                ssid: ssid.to_owned(),
                password: password.to_owned(),
                bssid: bssid.to_owned(),
                security: security.to_owned(),
                last_used_at: now,
            });
        }
        self.config
            .saved_networks
            .sort_by(|a, b| b.last_used_at.cmp(&a.last_used_at));
        self.config.saved_networks.truncate(MAX_SAVED_NETWORKS);
    }

    pub fn scan(&mut self) -> Result<Value, String> {
        if !is_available() {
            return Err("当前设备不支持并发 Wi-Fi 中继".into());
        }
        let iw = iw_bin().ok_or_else(|| "未找到 iw 工具".to_owned())?;
        let existed_before = sta_exists();
        ensure_sta_iface()?;
        let out = run_cmd(&iw, &["dev", STA_IFACE, "scan"]);
        if !existed_before && !self.config.enabled {
            remove_sta_iface();
        }
        let raw = out?;
        let networks = parse_iw_scan(&raw);
        self.last_scan = networks.clone();
        self.last_scan_at = Some(now_epoch());
        Ok(json!({
            "networks": networks,
            "scanned_at": self.last_scan_at,
        }))
    }

    pub fn apply_on_boot(&mut self) {
        if !self.config.enabled || self.config.ssid.trim().is_empty() || !is_available() {
            return;
        }
        set_oem_datastall_monitor(false);
        if !is_boot_ready() {
            // Cold boot: wait for OEM wlan0 + bridge0 IP; the 8s reconcile task will pick it up.
            return;
        }
        // Seamless adoption on zwrt-datad restart: keep an already-running STA stack alive.
        if sta_exists() && read_pid(WPA_PID_PATH).is_some() && read_pid(UDHCPC_PID_PATH).is_some() {
            set_wlan_ssr_level("RELATED");
            disable_sta_power_save();
            self.reconcile_routing();
            return;
        }
        if let Err(err) = self.start_stack(false) {
            self.last_error = Some(err);
        }
    }

    fn teardown_runtime(&mut self, delete_iface: bool) {
        kill_pidfile(UDHCPC_PID_PATH);
        kill_pidfile(WPA_PID_PATH);
        clear_policy_routes();
        clear_firewall_rules();
        sync_dnsmasq_upstream(None);
        let _ = fs::remove_file(LEASE_ENV_PATH);
        let _ = fs::remove_file(WPA_CONF_PATH);
        let _ = fs::remove_dir_all(WPA_CTRL_DIR);
        if delete_iface {
            remove_sta_iface();
            set_wlan_ssr_level("SYSTEM");
        }
        self.routing_active = false;
        self.applied_mode = AppliedMode::None;
        self.last_dhcp_kick = None;
        self.last_ap_relax = None;
        self.subnet_conflict = None;
    }

    fn start_stack(&mut self, wait_briefly: bool) -> Result<(), String> {
        let wpa_conf = render_wpa_conf(&self.config)?;
        set_oem_datastall_monitor(false);
        self.teardown_runtime(false);
        set_wlan_ssr_level("RELATED");
        if relax_5g_ap_for_concurrency() {
            self.last_ap_relax = Some(Instant::now());
        }
        ensure_sta_iface()?;
        write_udhcpc_script()?;

        fs::write(WPA_CONF_PATH, wpa_conf.as_bytes())
            .map_err(|e| format!("write wpa conf failed: {e}"))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(WPA_CONF_PATH, fs::Permissions::from_mode(0o600));
        let _ = fs::create_dir_all(WPA_CTRL_DIR);

        let wpa_bin = wpa_supplicant_bin().ok_or_else(|| "未找到 wpa_supplicant".to_owned())?;
        run_cmd(
            &wpa_bin,
            &[
                "-B",
                "-i",
                STA_IFACE,
                "-c",
                WPA_CONF_PATH,
                "-P",
                WPA_PID_PATH,
            ],
        )?;

        let dhcp_bin = udhcpc_bin().ok_or_else(|| "未找到 udhcpc".to_owned())?;
        run_cmd(
            &dhcp_bin,
            &[
                "-i",
                STA_IFACE,
                "-s",
                UDHCPC_SCRIPT_PATH,
                "-p",
                UDHCPC_PID_PATH,
                "-b",
                "-R",
                "-t",
                "6",
                "-T",
                "2",
            ],
        )?;

        self.last_error = None;
        if wait_briefly {
            // Brief grace poll (up to 4.5s) so interactive UI submits reflect connected state immediately.
            let deadline = Instant::now() + Duration::from_millis(4500);
            while Instant::now() < deadline {
                self.reconcile_routing();
                if self.routing_active || self.subnet_conflict.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(350));
            }
        } else {
            self.reconcile_routing();
        }
        Ok(())
    }

    pub fn update(&mut self, input: UpdateInput) -> Result<Value, String> {
        if !is_available() {
            return Err("当前设备不支持并发 Wi-Fi 中继".into());
        }
        let mut next = self.config.clone();
        let prev_ssid = next.ssid.clone();

        if let Some(ssid) = input.ssid {
            next.ssid = ssid.trim().to_owned();
        }
        if let Some(sec) = input.security {
            let s = sec.trim().to_ascii_lowercase();
            if matches!(s.as_str(), "auto" | "open" | "wpa2" | "wpa3") {
                next.security = s;
            } else {
                return Err("无效的加密方式".into());
            }
        }
        if let Some(bssid) = input.bssid {
            next.bssid = bssid.trim().to_ascii_lowercase();
        }
        if input.clear_password == Some(true) {
            next.password.clear();
        } else if let Some(pw) = input.password {
            if !pw.is_empty() {
                next.password = pw;
            } else if next.ssid != prev_ssid {
                // Switching to a different SSID with blank password: look up saved profile if any
                if let Some(saved) = next.saved_networks.iter().find(|n| n.ssid == next.ssid) {
                    next.password = saved.password.clone();
                } else {
                    next.password.clear();
                }
            }
        } else if next.ssid != prev_ssid {
            if let Some(saved) = next.saved_networks.iter().find(|n| n.ssid == next.ssid) {
                next.password = saved.password.clone();
            } else {
                next.password.clear();
            }
        }

        if let Some(v) = input.auto_failover {
            next.auto_failover = v;
        }
        if let Some(v) = input.block_cellular_ipv6 {
            next.block_cellular_ipv6 = v;
        }
        if let Some(v) = input.ipv6_enabled {
            next.ipv6_enabled = v;
        }
        if let Some(mode) = input.route_mode {
            let m = mode.trim().to_ascii_lowercase();
            if m == MODE_ALL_EXCEPT_CELLULAR || m == MODE_ONLY_SELECTED_REPEATER {
                next.route_mode = m;
            } else {
                return Err("无效的分流模式".into());
            }
        }
        if let Some(clients) = input.split_clients {
            next.split_clients = sanitize_split_clients(clients)?;
        }
        if let Some(en) = input.enabled {
            next.enabled = en;
        }

        if next.enabled {
            // Validate before committing
            render_wpa_conf(&next)?;
            set_oem_datastall_monitor(false);
        }

        let need_restart = next.enabled
            && (!self.config.enabled
                || next.ssid != self.config.ssid
                || next.password != self.config.password
                || next.bssid != self.config.bssid
                || next.security != self.config.security
                || read_pid(WPA_PID_PATH).is_none());

        self.config = next;
        if self.config.enabled && !self.config.ssid.is_empty() {
            let s = self.config.ssid.clone();
            let p = self.config.password.clone();
            let b = self.config.bssid.clone();
            let sec = self.config.security.clone();
            self.remember_saved_network(&s, &p, &b, &sec);
        }
        self.save_config()?;

        if !self.config.enabled {
            self.stop_stack();
        } else if need_restart {
            if let Err(err) = self.start_stack(true) {
                self.last_error = Some(err.clone());
                return Err(err);
            }
        } else {
            self.reconcile_routing();
        }
        Ok(self.status_view())
    }

    pub fn disconnect(&mut self) -> Result<Value, String> {
        self.config.enabled = false;
        self.save_config()?;
        self.stop_stack();
        Ok(self.status_view())
    }

    pub fn stop_runtime_for_reload(&mut self) {
        self.config.enabled = false;
        self.stop_stack();
    }

    fn stop_stack(&mut self) {
        // Restore cellular-only routing before turning the OEM watchdog back on.
        self.teardown_runtime(true);
        set_oem_datastall_monitor(true);
        self.last_error = None;
    }

    pub fn delete_saved(&mut self, ssid: &str) -> Result<Value, String> {
        let target = ssid.trim();
        self.config.saved_networks.retain(|n| n.ssid != target);
        self.save_config()?;
        Ok(self.status_view())
    }

    pub fn reconcile(&mut self) {
        if !self.config.enabled {
            return;
        }
        if !is_available() || !is_boot_ready() {
            return;
        }
        if !sta_exists() || read_pid(WPA_PID_PATH).is_none() {
            if let Err(err) = self.start_stack(false) {
                self.last_error = Some(err);
                return;
            }
        } else if read_pid(UDHCPC_PID_PATH).is_none() {
            if let Some(dhcp_bin) = udhcpc_bin() {
                let _ = write_udhcpc_script();
                let _ = run_cmd(
                    &dhcp_bin,
                    &[
                        "-i",
                        STA_IFACE,
                        "-s",
                        UDHCPC_SCRIPT_PATH,
                        "-p",
                        UDHCPC_PID_PATH,
                        "-b",
                        "-R",
                        "-t",
                        "6",
                        "-T",
                        "2",
                    ],
                );
            }
        }
        self.reconcile_routing();
    }

    fn split_macs(&self) -> Vec<String> {
        let mut macs: Vec<String> = self
            .config
            .split_clients
            .iter()
            .filter_map(|c| normalize_mac(&c.mac))
            .collect();
        macs.sort();
        macs.dedup();
        macs
    }

    fn effective_route_mode(&self) -> &'static str {
        if self.config.route_mode == MODE_ONLY_SELECTED_REPEATER {
            MODE_ONLY_SELECTED_REPEATER
        } else {
            MODE_ALL_EXCEPT_CELLULAR
        }
    }

    fn apply_disconnected_policy(&mut self) {
        self.routing_active = false;
        let route_mode = self.effective_route_mode();
        let split_macs = self.split_macs();
        let only_selected = route_mode == MODE_ONLY_SELECTED_REPEATER;

        if self.config.auto_failover
            || self.subnet_conflict.is_some()
            || (only_selected && split_macs.is_empty())
        {
            if self.applied_mode != AppliedMode::None {
                clear_policy_routes();
                clear_firewall_rules();
                sync_dnsmasq_upstream(None);
                self.applied_mode = AppliedMode::None;
            }
            return;
        }
        // auto_failover == false: keep repeater-bound LAN clients off cellular via table 108 blackhole,
        // while preserving rule 100 (LAN management 192.168.0.0/24) and 5G-assigned clients!
        if let Some((lan_ip, lan_pfx)) = read_bridge_ipv4() {
            let lan_cidr = format!("{}/{lan_pfx}", ipv4_network(lan_ip, lan_pfx));
            let desired = AppliedMode::Holdoff {
                lan_cidr: lan_cidr.clone(),
                block_v6: self.config.block_cellular_ipv6,
                route_mode: route_mode.to_owned(),
                split_macs: split_macs.clone(),
            };
            if self.applied_mode != desired || !routing_intact(&desired) {
                let ip = ip_bin();
                clear_policy_routes();
                clear_firewall_rules();
                run_cmd_ignore(
                    &ip,
                    &["route", "replace", "blackhole", "default", "table", ROUTE_TABLE],
                );
                run_cmd_ignore(
                    &ip,
                    &["rule", "add", "pref", RULE_PREF_LAN, "to", &lan_cidr, "lookup", "main"],
                );
                if only_selected {
                    run_cmd_ignore(
                        &ip,
                        &[
                            "rule",
                            "add",
                            "pref",
                            RULE_PREF_SPLIT,
                            "iif",
                            LAN_BRIDGE,
                            "fwmark",
                            SPLIT_FWMARK,
                            "lookup",
                            ROUTE_TABLE,
                        ],
                    );
                } else {
                    if !split_macs.is_empty() {
                        run_cmd_ignore(
                            &ip,
                            &[
                                "rule",
                                "add",
                                "pref",
                                RULE_PREF_SPLIT,
                                "iif",
                                LAN_BRIDGE,
                                "fwmark",
                                SPLIT_FWMARK,
                                "lookup",
                                "main",
                            ],
                        );
                    }
                    run_cmd_ignore(
                        &ip,
                        &[
                            "rule",
                            "add",
                            "pref",
                            RULE_PREF_BRIDGE,
                            "iif",
                            LAN_BRIDGE,
                            "lookup",
                            ROUTE_TABLE,
                        ],
                    );
                }
                install_mangle_split_marks(&split_macs);
                clear_ipv6_nat66_routing();
                install_v6_guard(self.config.block_cellular_ipv6, route_mode, &split_macs);
                sync_dnsmasq_upstream(None);
                self.applied_mode = desired;
            }
        }
    }

    fn reconcile_routing(&mut self) {
        let link = self.read_link();

        // Flush stale IP/lease immediately when link drops so a subsequent AP never inherits an old lease.
        if !link.connected {
            if read_sta_ipv4().is_some()
                || read_sta_ipv6().0.is_some()
                || Path::new(LEASE_ENV_PATH).exists()
            {
                let ip = ip_bin();
                run_cmd_ignore(&ip, &["-4", "addr", "flush", "dev", STA_IFACE]);
                run_cmd_ignore(&ip, &["-6", "addr", "flush", "dev", STA_IFACE, "scope", "global"]);
                let _ = fs::remove_file(LEASE_ENV_PATH);
            }
            self.last_dhcp_kick = None;
            self.last_v6_rs_kick = None;
            // If local 5GHz AP is in 160 MHz or DFS channel (e.g. after a previous 160 MHz
            // upstream or OEM reload), relax it to non-DFS 80 MHz so QCA6390 allows STA connect.
            let should_relax = self
                .last_ap_relax
                .map(|t| t.elapsed() >= Duration::from_secs(25))
                .unwrap_or(true);
            if should_relax && read_pid(WPA_PID_PATH).is_some() {
                self.last_ap_relax = Some(Instant::now());
                if relax_5g_ap_for_concurrency() {
                    kick_wpa_retry();
                }
            }
            self.apply_disconnected_policy();
            return;
        }
        self.last_ap_relax = None;

        if self.config.ipv6_enabled {
            let (cur_v6_addr, cur_v6_gw) = read_sta_ipv6();
            let need_rs = cur_v6_addr.is_none() || cur_v6_gw.is_none();
            let should_kick_rs = need_rs
                && self
                    .last_v6_rs_kick
                    .map(|t| t.elapsed() >= Duration::from_secs(30))
                    .unwrap_or(true);
            enable_sta_ipv6(true, should_kick_rs);
            if should_kick_rs {
                self.last_v6_rs_kick = Some(Instant::now());
            } else if !need_rs {
                self.last_v6_rs_kick = None;
            }
        } else {
            self.last_v6_rs_kick = None;
            enable_sta_ipv6(false, false);
        }

        let lease = read_lease_env();
        let sta_ip = read_sta_ipv4();

        let (Some(lease), Some((v4, pfx))) = (lease, sta_ip) else {
            // Link is up, waiting for DHCP: wake udhcpc immediately (SIGUSR1) instead of waiting 60s.
            let should_kick = self
                .last_dhcp_kick
                .map(|t| t.elapsed() >= Duration::from_secs(16))
                .unwrap_or(true);
            if should_kick {
                if let Some(pid) = read_pid(UDHCPC_PID_PATH) {
                    unsafe {
                        libc::kill(pid as libc::pid_t, libc::SIGUSR1);
                    }
                    self.last_dhcp_kick = Some(Instant::now());
                }
            }
            self.apply_disconnected_policy();
            return;
        };
        self.last_dhcp_kick = None;

        if lease.gateway.parse::<Ipv4Addr>().is_err() {
            self.apply_disconnected_policy();
            return;
        }

        if let Some((lan_ip, lan_pfx)) = read_bridge_ipv4() {
            if subnets_overlap(lan_ip, lan_pfx, v4, pfx) {
                let lan_net = ipv4_network(lan_ip, lan_pfx);
                self.subnet_conflict = Some(format!(
                    "上游 Wi-Fi 网段 ({v4}/{pfx}) 与本机 LAN ({lan_net}/{lan_pfx}) 冲突，已暂缓切换路由；请先到「LAN / DHCP」将本机网段改为其他网段（例如 192.168.8.1）。"
                ));
                self.apply_disconnected_policy();
                return;
            }
            self.subnet_conflict = None;

            let lan_cidr = format!("{}/{lan_pfx}", ipv4_network(lan_ip, lan_pfx));
            let sta_cidr = format!("{}/{pfx}", ipv4_network(v4, pfx));
            let src_s = v4.to_string();
            let route_mode = self.effective_route_mode();
            let only_selected = route_mode == MODE_ONLY_SELECTED_REPEATER;
            let split_macs = self.split_macs();
            let cell_dns = if only_selected {
                Vec::new()
            } else {
                read_cellular_dns_ips()
            };
            let (v6_addr, v6_gw_raw) = if self.config.ipv6_enabled {
                read_sta_ipv6()
            } else {
                (None, None)
            };
            let v6_gw = if v6_addr.is_some() { v6_gw_raw } else { None };
            let lan_v6_prefixes = if v6_gw.is_some() {
                read_lan_ipv6_prefixes()
            } else {
                Vec::new()
            };

            let desired = AppliedMode::Routing(AppliedRoute {
                lan_cidr: lan_cidr.clone(),
                sta_cidr: sta_cidr.clone(),
                src_ip: src_s.clone(),
                gateway: lease.gateway.clone(),
                block_v6: self.config.block_cellular_ipv6,
                route_mode: route_mode.to_owned(),
                split_macs: split_macs.clone(),
                cell_dns: cell_dns.clone(),
                v6_gw: v6_gw.clone(),
                lan_v6_prefixes: lan_v6_prefixes.clone(),
            });

            // Zero-flap fast path: do NOT delete/re-add rules or flush NAT chains when already intact!
            if self.applied_mode != desired || !routing_intact(&desired) {
                let ip = ip_bin();
                run_cmd_ignore(
                    &ip,
                    &[
                        "route", "replace", &sta_cidr, "dev", STA_IFACE, "src", &src_s, "table",
                        ROUTE_TABLE,
                    ],
                );
                run_cmd_ignore(
                    &ip,
                    &[
                        "route",
                        "replace",
                        "default",
                        "via",
                        &lease.gateway,
                        "dev",
                        STA_IFACE,
                        "table",
                        ROUTE_TABLE,
                    ],
                );

                clear_policy_rules_only();
                run_cmd_ignore(
                    &ip,
                    &["rule", "add", "pref", RULE_PREF_LAN, "to", &lan_cidr, "lookup", "main"],
                );
                // Keep router-local probes (such as OEM `zte_net_link_detect` querying
                // carrier-only DNS servers like `prefer_dns_auto`) pinned to the cellular
                // `main` table even when `pref 115 from all lookup 108` is active, so the
                // carrier DNS never rejects cross-ISP upstream Wi-Fi queries and triggers
                // false-positive datastall reboots.
                for dns_ip in &cell_dns {
                    let dst = format!("{dns_ip}/32");
                    run_cmd_ignore(
                        &ip,
                        &[
                            "rule",
                            "add",
                            "pref",
                            RULE_PREF_CELL_DNS,
                            "iif",
                            "lo",
                            "to",
                            &dst,
                            "lookup",
                            "main",
                        ],
                    );
                }
                run_cmd_ignore(
                    &ip,
                    &[
                        "rule",
                        "add",
                        "pref",
                        RULE_PREF_STA_SUBNET,
                        "to",
                        &sta_cidr,
                        "lookup",
                        ROUTE_TABLE,
                    ],
                );
                if only_selected {
                    // Whitelist mode: ONLY marked clients route through Table 108; everyone else & host stay on 5G main.
                    if !split_macs.is_empty() {
                        run_cmd_ignore(
                            &ip,
                            &[
                                "rule",
                                "add",
                                "pref",
                                RULE_PREF_SPLIT,
                                "iif",
                                LAN_BRIDGE,
                                "fwmark",
                                SPLIT_FWMARK,
                                "lookup",
                                ROUTE_TABLE,
                            ],
                        );
                    }
                } else {
                    // Default mode: all LAN clients route through Table 108 EXCEPT marked clients pinned to 5G main.
                    if !split_macs.is_empty() {
                        run_cmd_ignore(
                            &ip,
                            &[
                                "rule",
                                "add",
                                "pref",
                                RULE_PREF_SPLIT,
                                "iif",
                                LAN_BRIDGE,
                                "fwmark",
                                SPLIT_FWMARK,
                                "lookup",
                                "main",
                            ],
                        );
                    }
                    run_cmd_ignore(
                        &ip,
                        &[
                            "rule",
                            "add",
                            "pref",
                            RULE_PREF_BRIDGE,
                            "iif",
                            LAN_BRIDGE,
                            "lookup",
                            ROUTE_TABLE,
                        ],
                    );
                    run_cmd_ignore(
                        &ip,
                        &[
                            "rule",
                            "add",
                            "pref",
                            RULE_PREF_LOCAL,
                            "from",
                            "all",
                            "lookup",
                            ROUTE_TABLE,
                        ],
                    );
                }

                install_firewall_rules(self.config.block_cellular_ipv6, route_mode, &split_macs);
                if let Some(ref gw6) = v6_gw {
                    install_ipv6_nat66_routing(gw6, &lan_v6_prefixes, route_mode, &split_macs);
                } else {
                    clear_ipv6_nat66_routing();
                }
                set_wlan_ssr_level("RELATED");
                disable_sta_power_save();
                self.applied_mode = desired;
            }

            if only_selected {
                sync_dnsmasq_upstream(None);
            } else {
                let dns_list = if !lease.dns.is_empty() {
                    lease.dns.clone()
                } else {
                    vec![lease.gateway.clone()]
                };
                sync_dnsmasq_upstream(Some(&dns_list));
            }
            self.routing_active = true;
            self.last_error = None;
        }
    }

    fn read_link(&self) -> LinkInfo {
        if !sta_exists() {
            return LinkInfo::default();
        }
        let Some(iw) = iw_bin() else {
            return LinkInfo::default();
        };
        run_cmd(&iw, &["dev", STA_IFACE, "link"])
            .map(|s| parse_iw_link(&s))
            .unwrap_or_default()
    }

    fn read_wpa_state(&self) -> String {
        if !sta_exists() || read_pid(WPA_PID_PATH).is_none() {
            return String::new();
        }
        let Some(cli) = wpa_cli_bin() else {
            return String::new();
        };
        run_cmd(&cli, &["-p", WPA_CTRL_DIR, "-i", STA_IFACE, "status"])
            .ok()
            .and_then(|s| parse_wpa_status(&s).remove("wpa_state"))
            .unwrap_or_default()
    }

    pub fn status_view(&self) -> Value {
        let avail = is_available();
        let phy = discover_phy();
        let link = self.read_link();
        let lease = if self.config.enabled {
            read_lease_env()
        } else {
            None
        };
        let wpa_state = self.read_wpa_state();
        let state_code = if !self.config.enabled {
            "disabled"
        } else if self.subnet_conflict.is_some() {
            "subnet_conflict"
        } else if self.routing_active && link.connected {
            "connected"
        } else if link.connected {
            "acquiring_ip"
        } else if wpa_state == "4WAY_HANDSHAKE" || wpa_state == "ASSOCIATING" || wpa_state == "AUTHENTICATING" {
            "authenticating"
        } else {
            "connecting"
        };

        let saved_view: Vec<Value> = self
            .config
            .saved_networks
            .iter()
            .map(|n| {
                json!({
                    "ssid": n.ssid,
                    "bssid": n.bssid,
                    "security": n.security,
                    "has_password": !n.password.is_empty(),
                    "last_used_at": n.last_used_at,
                })
            })
            .collect();

        let lan_cidr = read_bridge_ipv4()
            .map(|(ip, p)| format!("{}/{p}", ipv4_network(ip, p)))
            .unwrap_or_default();
        let (v6_addr, v6_gw) = if link.connected && self.config.ipv6_enabled {
            read_sta_ipv6()
        } else {
            (None, None)
        };
        let ipv6_active = matches!(
            &self.applied_mode,
            AppliedMode::Routing(r)
                if r.v6_gw.is_some()
                    && (r.route_mode != MODE_ONLY_SELECTED_REPEATER || !r.split_macs.is_empty())
        );

        json!({
            "available": avail,
            "phy": phy,
            "iface": STA_IFACE,
            "lan_cidr": lan_cidr,
            "enabled": self.config.enabled,
            "state": state_code,
            "wpa_state": wpa_state,
            "routing_active": self.routing_active,
            "ipv6_active": ipv6_active,
            "failover_active": self.config.enabled && !self.routing_active && self.config.auto_failover,
            "subnet_conflict": self.subnet_conflict,
            "last_error": self.last_error,
            "config": {
                "ssid": self.config.ssid,
                "bssid": self.config.bssid,
                "security": self.config.security,
                "has_password": !self.config.password.is_empty(),
                "auto_failover": self.config.auto_failover,
                "block_cellular_ipv6": self.config.block_cellular_ipv6,
                "ipv6_enabled": self.config.ipv6_enabled,
                "route_mode": self.effective_route_mode(),
                "split_clients": self.config.split_clients,
            },
            "link": link,
            "lease": lease,
            "ipv6": {
                "addr": v6_addr,
                "gateway": v6_gw,
                "active": ipv6_active,
            },
            "saved_networks": saved_view,
            "last_scan": self.last_scan,
            "last_scan_at": self.last_scan_at,
        })
    }
}

fn parse_resolv_ipv4(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("nameserver") else {
            continue;
        };
        let Some(token) = rest.split_whitespace().next() else {
            continue;
        };
        if let Ok(ip) = token.parse::<Ipv4Addr>() {
            if !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast() {
                let s = ip.to_string();
                if !out.contains(&s) {
                    out.push(s);
                    if out.len() >= 4 {
                        break;
                    }
                }
            }
        }
    }
    out
}

fn read_cellular_dns_ips() -> Vec<String> {
    let mut out = fs::read_to_string(CELLULAR_RESOLV_PATH)
        .map(|text| parse_resolv_ipv4(&text))
        .unwrap_or_default();
    if out.is_empty() {
        let bin = std::env::var("ZWRT_DATAD_U50_CFG_BIN")
            .unwrap_or_else(|_| "/usr/bin/cfg".to_owned());
        if Path::new(&bin).is_file() {
            for key in ["prefer_dns_auto", "standby_dns_auto"] {
                if let Ok(raw) = run_cmd(&bin, &["get", key]) {
                    let trimmed = raw.trim();
                    if let Ok(ip) = trimmed.parse::<Ipv4Addr>() {
                        if !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast() {
                            let s = ip.to_string();
                            if !out.contains(&s) {
                                out.push(s);
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

fn clear_policy_rules_only() {
    let ip = ip_bin();
    for pref in [
        RULE_PREF_LAN,
        RULE_PREF_CELL_DNS,
        RULE_PREF_STA_SUBNET,
        RULE_PREF_SPLIT,
        RULE_PREF_BRIDGE,
        RULE_PREF_LOCAL,
    ] {
        for _ in 0..8 {
            if Command::new(&ip)
                .args(["rule", "del", "pref", pref])
                .output()
                .map(|o| !o.status.success())
                .unwrap_or(true)
            {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    struct FakeOemCfg {
        dir: PathBuf,
    }

    #[cfg(unix)]
    impl FakeOemCfg {
        fn new(value: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "datad-repeater-cfg-{}-{unique}",
                std::process::id()
            ));
            fs::create_dir(&dir).unwrap();
            let bin = dir.join("cfg");
            fs::write(
                &bin,
                r#"#!/bin/sh
printf '%s %s\n' "$1" "$2" >> "$0.calls"
case "$1:$2" in
  get:zte_dst_datastall_monitor_switch) cat "$0.state" ;;
  set:zte_dst_datastall_monitor_switch=0|set:zte_dst_datastall_monitor_switch=1)
    if [ -f "$0.fail" ]; then echo 'write refused' >&2; exit 1; fi
    if [ ! -f "$0.ignore" ]; then printf '%s\n' "${2#*=}" > "$0.state"; fi ;;
  *) exit 2 ;;
esac
"#,
            )
            .unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(dir.join("cfg.state"), value).unwrap();
            Self { dir }
        }

        fn disable(&self) -> Result<(), String> {
            self.set(false)
        }

        fn set(&self, enabled: bool) -> Result<(), String> {
            set_oem_datastall_monitor_with_cfg(self.dir.join("cfg").to_str().unwrap(), enabled)
        }

        fn calls(&self) -> String {
            fs::read_to_string(self.dir.join("cfg.calls")).unwrap()
        }
    }

    #[cfg(unix)]
    impl Drop for FakeOemCfg {
        fn drop(&mut self) {
            for name in ["cfg", "cfg.state", "cfg.calls", "cfg.fail", "cfg.ignore"] {
                let _ = fs::remove_file(self.dir.join(name));
            }
            let _ = fs::remove_dir(&self.dir);
        }
    }

    #[cfg(unix)]
    #[test]
    fn disables_oem_datastall_with_readback_without_flash_save() {
        let cfg = FakeOemCfg::new("1\n");
        cfg.disable().unwrap();
        // Enabling again must read the key, but must not write an already-disabled key.
        cfg.disable().unwrap();
        assert_eq!(
            cfg.calls(),
            concat!(
                "get zte_dst_datastall_monitor_switch\n",
                "set zte_dst_datastall_monitor_switch=0\n",
                "get zte_dst_datastall_monitor_switch\n",
                "get zte_dst_datastall_monitor_switch\n",
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn leaves_disabled_or_unsupported_oem_datastall_untouched() {
        for value in ["0\n", "\n"] {
            let cfg = FakeOemCfg::new(value);
            cfg.disable().unwrap();
            assert_eq!(cfg.calls(), "get zte_dst_datastall_monitor_switch\n");
        }
        let unsupported = FakeOemCfg::new("\n");
        unsupported.set(true).unwrap();
        assert_eq!(unsupported.calls(), "get zte_dst_datastall_monitor_switch\n");
    }

    #[cfg(unix)]
    #[test]
    fn restores_oem_datastall_on_shutdown_even_if_already_enabled() {
        let cfg = FakeOemCfg::new("1\n");
        cfg.disable().unwrap();
        cfg.set(true).unwrap();
        cfg.set(true).unwrap();
        assert_eq!(fs::read_to_string(cfg.dir.join("cfg.state")).unwrap(), "1\n");
        assert_eq!(
            cfg.calls(),
            concat!(
                "get zte_dst_datastall_monitor_switch\n",
                "set zte_dst_datastall_monitor_switch=0\n",
                "get zte_dst_datastall_monitor_switch\n",
                "get zte_dst_datastall_monitor_switch\n",
                "set zte_dst_datastall_monitor_switch=1\n",
                "get zte_dst_datastall_monitor_switch\n",
                "get zte_dst_datastall_monitor_switch\n",
                "set zte_dst_datastall_monitor_switch=1\n",
                "get zte_dst_datastall_monitor_switch\n",
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn reports_oem_datastall_write_or_readback_failure() {
        for enabled in [false, true] {
            let initial = if enabled { "0\n" } else { "1\n" };
            for marker in ["cfg.fail", "cfg.ignore"] {
                let cfg = FakeOemCfg::new(initial);
                fs::write(cfg.dir.join(marker), "").unwrap();
                assert!(
                    cfg.set(enabled).is_err(),
                    "failure must not be treated as success: {marker}, enabled={enabled}"
                );
                assert_eq!(fs::read_to_string(cfg.dir.join("cfg.state")).unwrap(), initial);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn oem_datastall_failures_do_not_abort_repeater_operations() {
        for enabled in [false, true] {
            let initial = if enabled { "0\n" } else { "1\n" };
            for failure in ["cfg.fail", "cfg.ignore", "cfg.state"] {
                let cfg = FakeOemCfg::new(initial);
                if failure == "cfg.state" {
                    // Simulate a failed cfg get as well as set and readback errors.
                    fs::remove_file(cfg.dir.join(failure)).unwrap();
                } else {
                    fs::write(cfg.dir.join(failure), "").unwrap();
                }
                let bin = cfg.dir.join("cfg");
                // The lifecycle-facing helper deliberately returns (), so OEM
                // errors cannot propagate into start/stop or boot adoption.
                set_oem_datastall_monitor_best_effort(bin.to_str().unwrap(), enabled);
                assert!(cfg.calls().starts_with("get zte_dst_datastall_monitor_switch\n"));
            }
        }
    }

    #[test]
    fn decodes_iw_utf8_ssid_and_parses_scan() {
        assert_eq!(unescape_iw_ssid(r"\xe4\xb8\xad\xe6\x96\x87WiFi"), "中文WiFi");
        let sample = "\
BSS 82:af:ca:b8:10:2b(on zwrt_sta0)
\tfreq: 5180
\tsignal: -22.00 dBm
\tcapability: ESS Privacy (0x1011)
\tSSID: CUDY-5G
\tRSN:\t * Version: 1
\t\t * Authentication suites: PSK SAE
BSS 80:af:ca:88:10:2b(on zwrt_sta0)
\tfreq: 2422
\tsignal: -18.00 dBm
\tcapability: ESS (0x0401)
\tSSID: \\xe6\\xb5\\x8b\\xe8\\xaf\\x95Open
BSS 82:af:ca:5c:ac:27(on zwrt_sta0)
\tfreq: 5220
\tsignal: -13.00 dBm
\tSSID: 
";
        let list = parse_iw_scan(sample);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].ssid, "测试Open");
        assert_eq!(list[0].band, "2.4G");
        assert_eq!(list[0].channel, 3);
        assert_eq!(list[0].security, "open");
        assert_eq!(list[1].ssid, "CUDY-5G");
        assert_eq!(list[1].band, "5G");
        assert_eq!(list[1].channel, 36);
        assert_eq!(list[1].security, "auto");
        assert_eq!(list[1].security_label, "WPA2/WPA3");
    }

    #[test]
    fn detects_subnet_conflicts() {
        assert!(subnets_overlap(
            "192.168.0.1".parse().unwrap(),
            24,
            "192.168.0.123".parse().unwrap(),
            24
        ));
        assert!(!subnets_overlap(
            "192.168.0.1".parse().unwrap(),
            24,
            "192.168.1.123".parse().unwrap(),
            24
        ));
        assert!(subnets_overlap(
            "192.168.0.1".parse().unwrap(),
            24,
            "192.168.5.10".parse().unwrap(),
            16
        ));
    }

    #[test]
    fn renders_wpa_conf_for_open_and_wpa3() {
        let mut cfg = Config {
            enabled: true,
            ssid: "测试WiFi".into(),
            password: "password123".into(),
            security: "auto".into(),
            ..Config::default()
        };
        let conf = render_wpa_conf(&cfg).unwrap();
        assert!(conf.contains("sae_pwe=2"));
        assert!(conf.contains("ssid=e6b58be8af9557694669"));
        assert!(conf.contains("key_mgmt=WPA-PSK SAE"));
        assert!(conf.contains("psk=\"password123\""));

        cfg.security = "wpa2".into();
        let wpa2_conf = render_wpa_conf(&cfg).unwrap();
        assert!(wpa2_conf.contains("key_mgmt=WPA-PSK\n"));
        assert!(wpa2_conf.contains("ieee80211w=1\n"));

        cfg.security = "open".into();
        cfg.password.clear();
        let open_conf = render_wpa_conf(&cfg).unwrap();
        assert!(open_conf.contains("key_mgmt=NONE"));
    }

    #[test]
    fn plans_non_dfs_80mhz_csa_for_160mhz_and_dfs_5g_ap() {
        let ap_160_ch36 = "\
state=ENABLED
freq=5180
channel=36
vht_oper_chwidth=2
he_oper_chwidth=2
ieee80211ac=1
ieee80211ax=1
";
        assert_eq!(
            plan_5g_ap_non_dfs_csa(ap_160_ch36),
            Some(vec![
                "5".into(),
                "5180".into(),
                "sec_channel_offset=1".into(),
                "center_freq1=5210".into(),
                "bandwidth=80".into(),
                "vht".into(),
                "he".into(),
            ])
        );

        let ap_160_ch48 = "\
state=ENABLED
freq=5240
vht_oper_chwidth=2
he_oper_chwidth=2
ieee80211ac=1
ieee80211ax=1
";
        assert_eq!(
            plan_5g_ap_non_dfs_csa(ap_160_ch48),
            Some(vec![
                "5".into(),
                "5240".into(),
                "sec_channel_offset=-1".into(),
                "center_freq1=5210".into(),
                "bandwidth=80".into(),
                "vht".into(),
                "he".into(),
            ])
        );

        let ap_dfs_ch52 = "\
state=ENABLED
freq=5260
vht_oper_chwidth=1
he_oper_chwidth=1
ieee80211ac=1
";
        assert_eq!(
            plan_5g_ap_non_dfs_csa(ap_dfs_ch52),
            Some(vec![
                "5".into(),
                "5180".into(),
                "sec_channel_offset=1".into(),
                "center_freq1=5210".into(),
                "bandwidth=80".into(),
                "vht".into(),
            ])
        );

        let ap_safe_80 = "\
state=ENABLED
freq=5180
vht_oper_chwidth=1
he_oper_chwidth=1
ieee80211ac=1
ieee80211ax=1
";
        assert_eq!(plan_5g_ap_non_dfs_csa(ap_safe_80), None);

        let ap_2g = "\
state=ENABLED
freq=2437
vht_oper_chwidth=0
";
        assert_eq!(plan_5g_ap_non_dfs_csa(ap_2g), None);
    }

    #[test]
    fn sanitizes_and_deduplicates_split_clients() {
        let list = sanitize_split_clients(vec![
            ClientRule {
                mac: "AA-BB-CC-DD-EE-FF".into(),
                name: "  Phone A  ".into(),
            },
            ClientRule {
                mac: "aa:bb:cc:dd:ee:ff".into(),
                name: "Phone A Renamed".into(),
            },
            ClientRule {
                mac: "11:22:33:44:55:66".into(),
                name: "TV".into(),
            },
        ])
        .unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].mac, "aa:bb:cc:dd:ee:ff");
        assert_eq!(list[0].name, "Phone A Renamed");
        assert_eq!(list[1].mac, "11:22:33:44:55:66");
        assert!(sanitize_split_clients(vec![ClientRule {
            mac: "not-a-mac".into(),
            name: "".into(),
        }])
        .is_err());
    }

    #[test]
    fn parses_sta_ipv6_address_and_ra_gateway() {
        let addr_out = "\
25: zwrt_sta0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500
    inet6 2408:8454:fc81:b8bf:bad4:bcff:fe8e:3323/64 scope global dynamic mngtmpaddr
       valid_lft forever preferred_lft forever
    inet6 fe80::bad4:bcff:fe8e:3323/64 scope link
";
        let route_out = "\
fe80::/64 proto kernel metric 256 pref medium
default via fe80::211:22ff:fe33:4512 proto ra metric 1024 expires 65532sec pref medium
";
        assert_eq!(
            parse_sta_ipv6_addr(addr_out).as_deref(),
            Some("2408:8454:fc81:b8bf:bad4:bcff:fe8e:3323")
        );
        assert_eq!(
            parse_sta_ipv6_gw(route_out).as_deref(),
            Some("fe80::211:22ff:fe33:4512")
        );
    }

    #[test]
    fn parses_cellular_resolv_ipv4_only() {
        let sample = "\
# generated by ppp
nameserver 58.20.127.238
nameserver 58.20.127.170
nameserver 2408:8001:2000:0003::ffff
nameserver 127.0.0.1
nameserver 58.20.127.238
";
        assert_eq!(
            parse_resolv_ipv4(sample),
            vec!["58.20.127.238".to_owned(), "58.20.127.170".to_owned()]
        );
    }
}
