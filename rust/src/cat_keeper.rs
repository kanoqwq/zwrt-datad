//! Local transparent rule-proxy supervisor ("养猫") with per-client MAC split routing.
//!
//! Runs a user-supplied ARMv7 rule-proxy core binary from `<data_dir>/cat/core`
//! using volatile runtime files in `/tmp/zwrt-cat` (avoiding flash wear) and
//! isolates its firewall/routing state completely from Wi-Fi Repeater (`108` /
//! `0x40000` / `ZWRT_REPEATER_*`), DNS Adblock (`/tmp/dnsmasq.d/*`), and OEM
//! chains:
//! - Policy routing table: `118`, `ip rule` priority `95`
//! - TPROXY fwmark: `0x80000/0x80000`
//! - Core outbound routing-mark: `7894` (`0x1ed6`)
//! - Chains: `ZWRT_CAT_*` on `-i bridge0` only (never `OUTPUT`)
//! - Non-selected LAN clients bypass all intercept chains and retain full
//!   Qualcomm IPA / SFE hardware offload.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};

const LAN_BRIDGE: &str = "bridge0";
const CONFIG_FILE: &str = "cat-keeper.json";
const CAT_SUBDIR: &str = "cat";
const DATA_SUBDIR: &str = "data";
const CORE_FILENAME: &str = "core";
const CORE_GZ_FILENAME: &str = "core.gz";
const CORE_VER_FILENAME: &str = "core.ver";
const USER_YAML_FILENAME: &str = "config.yaml";

const RUNTIME_DIR: &str = "/tmp/zwrt-cat";
const RUNTIME_CORE: &str = "/tmp/zwrt-cat/core";
const RUNTIME_YAML: &str = "/tmp/zwrt-cat/runtime.yaml";
const RUNTIME_PID: &str = "/tmp/zwrt-cat/core.pid";
const RUNTIME_LOG: &str = "/tmp/zwrt-cat/core.log";

pub const MAX_CORE_UPLOAD_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_DATA_UPLOAD_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_YAML_BYTES: usize = 4 * 1024 * 1024;
const COMPRESS_CORE_THRESHOLD_BYTES: usize = 16 * 1024 * 1024;
const MIN_CACHE_HEADROOM_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RUNTIME_LOG_BYTES: u64 = 512 * 1024;
const KEEP_RUNTIME_LOG_BYTES: usize = 64 * 1024;
const MAX_SPLIT_CLIENTS: usize = 32;

const REDIR_PORT: u16 = 7892;
const TPROXY_PORT: u16 = 7893;
const MIXED_PORT: u16 = 7890;
const DNS_PORT: u16 = 1053;
const CONTROLLER_PORT: u16 = 19090;
const CORE_ROUTING_MARK: u32 = 7894;

// Completely disjoint from Wi-Fi Repeater (table 108, pref 100/105/108/110/115, mark 0x40000).
const ROUTE_TABLE: &str = "118";
const REPEATER_ROUTE_TABLE: &str = "108";
const RULE_PREF_TPROXY: &str = "95";
const RULE_PREF_REPEATER_OUTBOUND: &str = "112";
const TPROXY_FWMARK: &str = "0x80000/0x80000";

const CHAIN_DNS: &str = "ZWRT_CAT_DNS";
const CHAIN_TCP: &str = "ZWRT_CAT_TCP";
const CHAIN_TCP_DO: &str = "ZWRT_CAT_TCP_DO";
const CHAIN_TPROXY: &str = "ZWRT_CAT_TPROXY";
const CHAIN_TPROXY_DO: &str = "ZWRT_CAT_TPROXY_DO";
const CHAIN_V6_BLOCK: &str = "ZWRT_CAT_V6_BLOCK";
const CHAIN_DNS6: &str = "ZWRT_CAT_DNS6";
const CHAIN_TPROXY6: &str = "ZWRT_CAT_TPROXY6";
const CHAIN_TPROXY6_DO: &str = "ZWRT_CAT_TPROXY6_DO";

pub const PROXY_MODE_MIXED: &str = "mixed";
pub const PROXY_MODE_REDIR: &str = "redir";
pub const PROXY_MODE_TPROXY: &str = "tproxy";

pub const ROUTE_MODE_ONLY_SELECTED: &str = "only_selected";
pub const ROUTE_MODE_ALL_EXCEPT_SELECTED: &str = "all_except_selected";

pub const RULE_MODE_RULE: &str = "rule";
pub const RULE_MODE_GLOBAL: &str = "global";
pub const RULE_MODE_DIRECT: &str = "direct";

const BYPASS_CIDRS_V4: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "224.0.0.0/4",
    "240.0.0.0/4",
];

const BYPASS_CIDRS_V6: &[&str] = &[
    "::1/128",
    "fc00::/7",
    "fe80::/10",
    "ff00::/8",
];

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
    #[serde(default = "default_proxy_mode")]
    pub proxy_mode: String,
    #[serde(default = "default_rule_mode")]
    pub rule_mode: String,
    #[serde(default = "default_route_mode")]
    pub route_mode: String,
    #[serde(default)]
    pub proxy_clients: Vec<ClientRule>,
    #[serde(default = "default_true")]
    pub block_ipv6_leak: bool,
    #[serde(default)]
    pub ipv6_proxy: bool,
    #[serde(default = "default_true")]
    pub hijack_dns: bool,
    #[serde(default = "default_true")]
    pub allow_lan_mixed: bool,
    #[serde(default)]
    pub prefer_repeater_outbound: bool,
    #[serde(default)]
    pub subscription_url: String,
    #[serde(default)]
    pub subscription_name: String,
    #[serde(default)]
    pub subscription_ua: String,
    #[serde(default)]
    pub subscription_updated_at: u64,
    #[serde(default)]
    pub selected_groups: BTreeMap<String, String>,
}

fn default_proxy_mode() -> String {
    PROXY_MODE_MIXED.to_owned()
}
fn default_rule_mode() -> String {
    RULE_MODE_RULE.to_owned()
}
fn default_route_mode() -> String {
    ROUTE_MODE_ONLY_SELECTED.to_owned()
}
fn default_true() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            proxy_mode: default_proxy_mode(),
            rule_mode: default_rule_mode(),
            route_mode: default_route_mode(),
            proxy_clients: Vec::new(),
            block_ipv6_leak: true,
            ipv6_proxy: false,
            hijack_dns: true,
            allow_lan_mixed: true,
            prefer_repeater_outbound: false,
            subscription_url: String::new(),
            subscription_name: String::new(),
            subscription_ua: String::new(),
            subscription_updated_at: 0,
            selected_groups: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct UpdateInput {
    pub enabled: Option<bool>,
    pub proxy_mode: Option<String>,
    pub rule_mode: Option<String>,
    pub route_mode: Option<String>,
    pub proxy_clients: Option<Vec<ClientRule>>,
    pub block_ipv6_leak: Option<bool>,
    pub ipv6_proxy: Option<bool>,
    pub hijack_dns: Option<bool>,
    pub allow_lan_mixed: Option<bool>,
    pub prefer_repeater_outbound: Option<bool>,
    pub subscription_url: Option<String>,
    pub subscription_name: Option<String>,
    pub subscription_ua: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CoreInfo {
    pub installed: bool,
    pub compressed: bool,
    pub bytes: u64,
    pub sha256: String,
    pub version: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct DownloadState {
    pub active: bool,
    pub kind: String,
    pub label: String,
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
    pub error: String,
}

impl DownloadState {
    pub fn start(
        lock: &Arc<StdMutex<Self>>,
        kind: &str,
        label: &str,
        stage: &str,
    ) -> Result<Self, String> {
        let mut g = lock.lock().map_err(|_| "下载状态锁异常".to_owned())?;
        if g.active {
            return Err("已有下载任务正在进行，请等待当前任务完成".to_owned());
        }
        *g = Self {
            active: true,
            kind: kind.to_owned(),
            label: label.to_owned(),
            stage: stage.to_owned(),
            downloaded_bytes: 0,
            total_bytes: 0,
            percent: 0,
            error: String::new(),
        };
        Ok(g.clone())
    }

    pub fn set_stage(lock: &Arc<StdMutex<Self>>, stage: &str) {
        if let Ok(mut g) = lock.lock() {
            g.stage = stage.to_owned();
        }
    }

    pub fn set_progress(lock: &Arc<StdMutex<Self>>, downloaded: u64, total: u64) {
        if let Ok(mut g) = lock.lock() {
            g.downloaded_bytes = downloaded;
            g.total_bytes = total;
            g.percent = if total > 0 {
                ((downloaded.saturating_mul(100)) / total).min(99) as u8
            } else {
                0
            };
        }
    }

    pub fn finish_ok(lock: &Arc<StdMutex<Self>>) {
        if let Ok(mut g) = lock.lock() {
            g.active = false;
            g.stage = "done".to_owned();
            g.percent = 100;
            g.error.clear();
        }
    }

    pub fn finish_err(lock: &Arc<StdMutex<Self>>, err: String) {
        if let Ok(mut g) = lock.lock() {
            g.active = false;
            g.stage = "error".to_owned();
            g.error = err;
        }
    }

    pub fn snapshot(lock: &Arc<StdMutex<Self>>) -> Self {
        lock.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DataFileInfo {
    pub name: String,
    pub bytes: u64,
    pub updated_at: u64,
    #[serde(default)]
    pub compressed: bool,
}

pub struct Store {
    data_dir: PathBuf,
    config: Config,
    controller_secret: String,
    child: Option<Child>,
    started_at: Option<u64>,
    last_error: String,
    restart_failures: u32,
    next_retry_at: Option<Instant>,
    firewall_active: bool,
    /// Cached `(mtime, bytes, sha256, version)` so `status_json()` never re-hashes
    /// a 20 MB core binary on every poll.
    cached_core_meta: Option<(u64, u64, String, String)>,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_file(path: &Path) -> String {
    let Ok(mut f) = File::open(path) else {
        return String::new();
    };
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return String::new(),
        }
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn find_bin(candidates: &[&str]) -> Option<String> {
    for c in candidates {
        if Path::new(c).exists() {
            return Some((*c).to_owned());
        }
    }
    None
}

fn iptables_bin() -> String {
    find_bin(&["/usr/sbin/iptables", "/sbin/iptables"]).unwrap_or_else(|| "iptables".to_owned())
}

fn ip6tables_bin() -> String {
    find_bin(&["/usr/sbin/ip6tables", "/sbin/ip6tables"]).unwrap_or_else(|| "ip6tables".to_owned())
}

fn ip_bin() -> String {
    find_bin(&["/sbin/ip", "/usr/sbin/ip", "/bin/ip"]).unwrap_or_else(|| "ip".to_owned())
}

fn run_cmd_ok(bin: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .map_err(|e| format!("{bin} 执行失败: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(format!(
            "{bin} {} 失败: {}",
            args.join(" "),
            if stderr.is_empty() {
                out.status.to_string()
            } else {
                stderr
            }
        ))
    }
}

fn run_cmd_ignore(bin: &str, args: &[&str]) {
    let _ = Command::new(bin)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn run_cmd_check(bin: &str, args: &[&str]) -> bool {
    Command::new(bin)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn normalize_mac(raw: &str) -> Option<String> {
    let cleaned = raw.trim().replace('-', ":").to_ascii_lowercase();
    let parts: Vec<&str> = cleaned.split(':').collect();
    if parts.len() != 6 {
        return None;
    }
    for p in &parts {
        if p.len() != 2 || !p.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
    }
    Some(cleaned)
}

pub fn sanitize_clients(input: Vec<ClientRule>) -> Result<Vec<ClientRule>, String> {
    if input.len() > MAX_SPLIT_CLIENTS {
        return Err(format!("分流设备最多配置 {MAX_SPLIT_CLIENTS} 台"));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(input.len());
    for item in input {
        let mac = normalize_mac(&item.mac)
            .ok_or_else(|| format!("MAC 地址格式无效: {}", item.mac))?;
        if seen.insert(mac.clone()) {
            let name = item
                .name
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(48)
                .collect();
            out.push(ClientRule { mac, name });
        }
    }
    Ok(out)
}

pub fn validate_data_filename(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 64 {
        return Err("数据文件名长度需在 1..64 字符之间".to_owned());
    }
    if name.starts_with('.') || name.contains("..") || name.contains('/') || name.contains('\\') {
        return Err("数据文件名不合法".to_owned());
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err("数据文件名仅支持字母、数字及 . _ -".to_owned());
    }
    Ok(name.to_owned())
}

pub fn validate_http_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() > 2048 || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("链接格式无效".to_owned());
    }
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("链接必须以 https:// 或 http:// 开头".to_owned());
    }
    Ok(trimmed.to_owned())
}

/// Validates that `bytes` is a 32-bit little-endian ARM ELF executable (`EM_ARM = 40`).
pub fn validate_arm32_elf(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 52 {
        return Err("文件过小，不是有效的可执行核心".to_owned());
    }
    if &bytes[0..4] != b"\x7fELF" {
        return Err("文件不是 ELF 可执行程序（请上传 ARMv7 可执行文件或 .gz/.tar.gz 压缩包）".to_owned());
    }
    let class = bytes[4];
    let endian = bytes[5];
    let machine = u16::from_le_bytes([bytes[18], bytes[19]]);
    if class != 1 || endian != 1 || machine != 40 {
        return Err(format!(
            "架构不匹配：需要 ARMv7 (32-bit ARM) 可执行文件（当前 ELF class={class}, machine={machine}）"
        ));
    }
    Ok(())
}

fn read_first_bytes(path: &Path, count: usize) -> Result<Vec<u8>, String> {
    let mut f = File::open(path).map_err(|e| format!("打开文件失败: {e}"))?;
    let mut buf = vec![0u8; count];
    let n = f.read(&mut buf).map_err(|e| format!("读取文件头失败: {e}"))?;
    buf.truncate(n);
    Ok(buf)
}

fn gzip_decompress_to_file(gz_path: &Path, out_path: &Path) -> Result<u64, String> {
    let out_file = File::create(out_path).map_err(|e| format!("创建解压目标文件失败: {e}"))?;
    let status = Command::new("gzip")
        .args(["-dc"])
        .arg(gz_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("调用 gzip 解压失败: {e}"))?;
    if !status.success() {
        return Err("gzip 解压失败，请确认压缩包完整".to_owned());
    }
    let len = fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        return Err("gzip 解压结果为空".to_owned());
    }
    if len > MAX_CORE_UPLOAD_BYTES as u64 {
        return Err("解压后核心超过 64 MiB 限制".to_owned());
    }
    Ok(len)
}

fn gzip_compress_file(in_path: &Path, gz_path: &Path) -> Result<u64, String> {
    let gz_file = File::create(gz_path).map_err(|e| format!("创建压缩目标文件失败: {e}"))?;
    let status = Command::new("gzip")
        .args(["-c"])
        .arg(in_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(gz_file))
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("调用 gzip 压缩失败: {e}"))?;
    if !status.success() {
        return Err("gzip 压缩核心失败".to_owned());
    }
    let len = fs::metadata(gz_path).map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        return Err("gzip 压缩结果为空".to_owned());
    }
    Ok(len)
}

fn find_largest_arm32_elf_path(dir: &Path, best: &mut Option<(PathBuf, u64)>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| e.to_string())?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            find_largest_arm32_elf_path(&path, best)?;
        } else if path.is_file() {
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            if len < 52 || len > MAX_CORE_UPLOAD_BYTES as u64 {
                continue;
            }
            if let Ok(head) = read_first_bytes(&path, 64) {
                if validate_arm32_elf(&head).is_ok()
                    && best.as_ref().is_none_or(|(_, b_len)| len > *b_len)
                {
                    *best = Some((path, len));
                }
            }
        }
    }
    Ok(())
}

/// Prepared core artifact ready for fast atomic installation without holding any lock during gzip/unpack.
pub struct PreparedCore {
    stage_dir: PathBuf,
    payload_path: PathBuf,
    compressed: bool,
    payload_bytes: u64,
    version: String,
}

impl Drop for PreparedCore {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.stage_dir);
    }
}

/// Validates and prepares an ARMv7 core from a file on disk (raw ELF, `.gz`, or `.tar.gz`),
/// using file-to-file gzip so pipe deadlocks and large heap copies are impossible.
pub fn prepare_core_from_file(input_path: &Path) -> Result<PreparedCore, String> {
    let input_len = fs::metadata(input_path)
        .map(|m| m.len())
        .map_err(|e| format!("读取核心文件失败: {e}"))?;
    if input_len == 0 {
        return Err("核心文件为空".to_owned());
    }
    if input_len > MAX_CORE_UPLOAD_BYTES as u64 {
        return Err("核心文件超过 64 MiB 限制".to_owned());
    }
    let stage = PathBuf::from(format!("/tmp/zwrt-cat-prep-{}", random_hex(6)));
    fs::create_dir_all(&stage).map_err(|e| format!("创建临时目录失败: {e}"))?;

    let work = (|| -> Result<PreparedCore, String> {
        let head = read_first_bytes(input_path, 64)?;
        let (elf_path, elf_len, reusable_gz): (PathBuf, u64, Option<PathBuf>) =
            if head.len() >= 4 && &head[0..4] == b"\x7fELF" {
                validate_arm32_elf(&head)?;
                let dst = stage.join("core.elf");
                fs::copy(input_path, &dst).map_err(|e| format!("复制核心文件失败: {e}"))?;
                (dst, input_len, None)
            } else if head.len() >= 2 && head[0] == 0x1f && head[1] == 0x8b {
                let gz_copy = stage.join("input.gz");
                fs::copy(input_path, &gz_copy).map_err(|e| format!("复制压缩包失败: {e}"))?;
                let unpacked = stage.join("unpacked.bin");
                let unpacked_len = gzip_decompress_to_file(&gz_copy, &unpacked)?;
                let uhead = read_first_bytes(&unpacked, 64)?;
                if uhead.len() >= 4 && &uhead[0..4] == b"\x7fELF" {
                    validate_arm32_elf(&uhead)?;
                    (unpacked, unpacked_len, Some(gz_copy))
                } else {
                    let _ = fs::remove_file(&unpacked);
                    let tar_dir = stage.join("tar");
                    fs::create_dir_all(&tar_dir).map_err(|e| e.to_string())?;
                    let tar_status = Command::new("tar")
                        .args(["-xzf"])
                        .arg(&gz_copy)
                        .arg("-C")
                        .arg(&tar_dir)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .map_err(|e| format!("调用 tar 解压失败: {e}"))?;
                    if !tar_status.success() {
                        return Err("压缩包内未找到有效的 ARMv7 ELF 可执行文件".to_owned());
                    }
                    let mut best: Option<(PathBuf, u64)> = None;
                    find_largest_arm32_elf_path(&tar_dir, &mut best)?;
                    let (best_path, best_len) = best.ok_or_else(|| {
                        "压缩包内未找到有效的 ARMv7 (32-bit ARM) 可执行核心".to_owned()
                    })?;
                    (best_path, best_len, None)
                }
            } else {
                return Err(
                    "无法识别的文件格式：请上传 ARMv7 ELF 二进制、.gz 或 .tar.gz 压缩包".to_owned(),
                );
            };

        #[cfg(unix)]
        let _ = fs::set_permissions(&elf_path, fs::Permissions::from_mode(0o755));
        let version = probe_core_version(&elf_path);

        if elf_len > COMPRESS_CORE_THRESHOLD_BYTES as u64 {
            let gz_out = if let Some(existing_gz) = reusable_gz {
                existing_gz
            } else {
                let target_gz = stage.join("core.gz");
                gzip_compress_file(&elf_path, &target_gz)?;
                target_gz
            };
            let gz_len = fs::metadata(&gz_out).map(|m| m.len()).unwrap_or(0);
            Ok(PreparedCore {
                stage_dir: stage.clone(),
                payload_path: gz_out,
                compressed: true,
                payload_bytes: gz_len,
                version,
            })
        } else {
            Ok(PreparedCore {
                stage_dir: stage.clone(),
                payload_path: elf_path,
                compressed: false,
                payload_bytes: elf_len,
                version,
            })
        }
    })();

    if work.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    work
}

pub fn prepare_core_from_bytes(raw: &[u8]) -> Result<PreparedCore, String> {
    if raw.is_empty() {
        return Err("上传的核心文件为空".to_owned());
    }
    if raw.len() > MAX_CORE_UPLOAD_BYTES {
        return Err("核心文件超过 64 MiB 限制".to_owned());
    }
    let tmp = PathBuf::from(format!("/tmp/zwrt-cat-up-{}", random_hex(6)));
    fs::write(&tmp, raw).map_err(|e| format!("写入临时文件失败: {e}"))?;
    let res = prepare_core_from_file(&tmp);
    let _ = fs::remove_file(&tmp);
    res
}

/// Decodes a subscription payload (supports plain YAML or standard base64-wrapped YAML)
/// and performs sanity validation so HTML error pages are rejected clearly.
pub fn decode_and_validate_yaml(raw: &[u8]) -> Result<String, String> {
    if raw.is_empty() {
        return Err("配置内容为空".to_owned());
    }
    if raw.len() > MAX_YAML_BYTES {
        return Err("配置文件超过 4 MiB 限制".to_owned());
    }
    let text = String::from_utf8(raw.to_vec())
        .map_err(|_| "配置文件不是有效的 UTF-8 文本".to_owned())?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("配置内容为空".to_owned());
    }
    // Check if it looks like plain YAML first
    if looks_like_rule_yaml(trimmed) {
        return Ok(text);
    }
    // Try base64 decode (some providers wrap YAML in base64)
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if let Ok(decoded_bytes) = BASE64_STANDARD.decode(&compact) {
        if let Ok(decoded_text) = String::from_utf8(decoded_bytes) {
            if looks_like_rule_yaml(decoded_text.trim()) {
                return Ok(decoded_text);
            }
        }
    }
    if trimmed.starts_with('<') || trimmed.to_ascii_lowercase().contains("<html") {
        return Err("获取到的内容是网页而非 YAML 配置，请检查订阅链接是否有效".to_owned());
    }
    Err("配置中未检测到 proxies / proxy-providers / proxy-groups / rules 字段，请提供标准 YAML 规则配置".to_owned())
}

fn looks_like_rule_yaml(text: &str) -> bool {
    for line in text.lines() {
        let l = line.trim_end();
        if l.starts_with("proxies:")
            || l.starts_with("proxy-providers:")
            || l.starts_with("proxy-groups:")
            || l.starts_with("rules:")
        {
            return true;
        }
    }
    false
}

/// Checks if a YAML line starts a top-level mapping key (column 0, not blank/comment/list).
fn top_level_key(line: &str) -> Option<&str> {
    if line.is_empty() {
        return None;
    }
    let first = line.as_bytes()[0];
    if first == b' ' || first == b'\t' || first == b'#' || first == b'-' {
        return None;
    }
    let idx = line.find(':')?;
    let key = line[..idx].trim();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

/// Generates `/tmp/zwrt-cat/runtime.yaml` from the user's original YAML without
/// modifying the original file on flash:
/// - Forces safe local ports (`redir-port`, `tproxy-port`, `mixed-port`),
///   loopback `external-controller` + random `secret`, and `routing-mark`
/// - Forces `tun.enable: false` so Qualcomm IPA hardware acceleration is never killed
/// - Preserves user's custom `dns:` subkeys if present (while enforcing `enable: true`,
///   `listen: 0.0.0.0:1053`, and `ipv6`), or injects a sensible Fake-IP default `dns:` block
pub fn build_runtime_yaml(user_yaml: &str, cfg: &Config, secret: &str) -> String {
    const STRIP_TOP_KEYS: &[&str] = &[
        "port",
        "socks-port",
        "redir-port",
        "tproxy-port",
        "mixed-port",
        "allow-lan",
        "bind-address",
        "external-controller",
        "external-controller-tls",
        "external-ui",
        "secret",
        "routing-mark",
        "mode",
        "log-level",
        "ipv6",
        "tun",
        "profile",
    ];

    let mut preserved = String::with_capacity(user_yaml.len() + 512);
    let mut skip_section = false;
    let mut in_dns = false;
    let mut saw_dns = false;
    let mut dns_lines: Vec<String> = Vec::new();

    for raw_line in user_yaml.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some(key) = top_level_key(line) {
            if in_dns {
                in_dns = false;
            }
            if key == "dns" {
                saw_dns = true;
                in_dns = true;
                skip_section = false;
                continue;
            }
            if STRIP_TOP_KEYS.contains(&key) {
                skip_section = true;
                continue;
            }
            skip_section = false;
        }
        if in_dns {
            dns_lines.push(line.to_owned());
        } else if !skip_section {
            preserved.push_str(line);
            preserved.push('\n');
        }
    }

    let mode = match cfg.rule_mode.as_str() {
        RULE_MODE_GLOBAL => RULE_MODE_GLOBAL,
        RULE_MODE_DIRECT => RULE_MODE_DIRECT,
        _ => RULE_MODE_RULE,
    };
    let bind_addr = if cfg.allow_lan_mixed { "\"*\"" } else { "\"127.0.0.1\"" };
    let allow_lan = if cfg.allow_lan_mixed { "true" } else { "false" };
    let ipv6 = if cfg.ipv6_proxy { "true" } else { "false" };

    let mut out = String::with_capacity(preserved.len() + 1024);
    out.push_str("# Managed runtime config generated by zwrt-datad (do not edit directly)\n");
    out.push_str(&format!("mixed-port: {MIXED_PORT}\n"));
    out.push_str(&format!("redir-port: {REDIR_PORT}\n"));
    out.push_str(&format!("tproxy-port: {TPROXY_PORT}\n"));
    out.push_str(&format!("allow-lan: {allow_lan}\n"));
    out.push_str(&format!("bind-address: {bind_addr}\n"));
    out.push_str(&format!("mode: {mode}\n"));
    out.push_str("log-level: warning\n");
    out.push_str(&format!("ipv6: {ipv6}\n"));
    out.push_str(&format!("routing-mark: {CORE_ROUTING_MARK}\n"));
    out.push_str(&format!("external-controller: 127.0.0.1:{CONTROLLER_PORT}\n"));
    out.push_str(&format!("secret: \"{secret}\"\n"));
    out.push_str("profile:\n  store-selected: true\n  store-fake-ip: false\n");
    out.push_str("tun:\n  enable: false\n");

    if saw_dns {
        out.push_str("dns:\n");
        out.push_str("  enable: true\n");
        out.push_str(&format!("  listen: 0.0.0.0:{DNS_PORT}\n"));
        out.push_str(&format!("  ipv6: {ipv6}\n"));
        let mut skip_dns_subkey = false;
        let mut dns_sub_indent: usize = 0;
        for line in &dns_lines {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let indent = line.len() - line.trim_start().len();
            if skip_dns_subkey {
                if indent > dns_sub_indent {
                    continue;
                }
                skip_dns_subkey = false;
            }
            if let Some(colon) = trimmed.find(':') {
                let subkey = trimmed[..colon].trim();
                if matches!(subkey, "enable" | "listen" | "ipv6") && indent <= 4 {
                    skip_dns_subkey = true;
                    dns_sub_indent = indent;
                    continue;
                }
            }
            out.push_str(line);
            out.push('\n');
        }
    } else {
        out.push_str(&format!(
            "dns:\n\
             \x20\x20enable: true\n\
             \x20\x20listen: 0.0.0.0:{DNS_PORT}\n\
             \x20\x20ipv6: {ipv6}\n\
             \x20\x20enhanced-mode: fake-ip\n\
             \x20\x20fake-ip-range: 198.18.0.1/16\n\
             \x20\x20default-nameserver:\n\
             \x20\x20\x20\x20- 223.5.5.5\n\
             \x20\x20\x20\x20- 119.29.29.29\n\
             \x20\x20nameserver:\n\
             \x20\x20\x20\x20- https://dns.alidns.com/dns-query\n\
             \x20\x20\x20\x20- https://doh.pub/dns-query\n\
             \x20\x20fake-ip-filter:\n\
             \x20\x20\x20\x20- \"*.lan\"\n\
             \x20\x20\x20\x20- \"*.local\"\n\
             \x20\x20\x20\x20- \"+.msftconnecttest.com\"\n\
             \x20\x20\x20\x20- \"+.msftncsi.com\"\n"
        ));
    }

    out.push_str(&preserved);
    out
}

fn read_pid_file() -> Option<u32> {
    fs::read_to_string(RUNTIME_PID)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&p| p > 1)
}

fn pid_alive(pid: u32) -> bool {
    let status_path = format!("/proc/{pid}/status");
    let Ok(text) = fs::read_to_string(&status_path) else {
        return false;
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("State:") {
            let state = rest.trim();
            return !state.starts_with('Z') && !state.starts_with('X');
        }
    }
    true
}

fn pid_rss_kb(pid: u32) -> Option<u64> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb = rest.split_whitespace().next()?.parse::<u64>().ok()?;
            return Some(kb);
        }
    }
    None
}

fn kill_pid(pid: u32) {
    if !pid_alive(pid) {
        return;
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    for _ in 0..20 {
        if !pid_alive(pid) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
    }
}

fn atomic_write_file(path: &Path, data: &[u8], mode: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    let tmp = path.with_extension(format!("tmp-{}", random_hex(4)));
    {
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("写入临时文件失败: {e}"))?;
        f.write_all(data)
            .map_err(|e| format!("写入数据失败: {e}"))?;
        let _ = f.sync_all();
    }
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = mode;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("替换目标文件失败: {e}")
    })
}

fn teardown_firewall() {
    let ipt = iptables_bin();
    let ip6t = ip6tables_bin();
    let ip = ip_bin();

    // Remove jump rules from built-in chains
    for _ in 0..4 {
        if !run_cmd_check(&ipt, &["-t", "nat", "-D", "PREROUTING", "-j", CHAIN_DNS]) {
            break;
        }
    }
    for _ in 0..4 {
        if !run_cmd_check(&ipt, &["-t", "nat", "-D", "PREROUTING", "-j", CHAIN_TCP]) {
            break;
        }
    }
    for _ in 0..4 {
        if !run_cmd_check(
            &ipt,
            &["-t", "mangle", "-D", "PREROUTING", "-j", CHAIN_TPROXY],
        ) {
            break;
        }
    }
    for (tbl, ch) in [
        ("nat", CHAIN_DNS),
        ("nat", CHAIN_TCP),
        ("nat", CHAIN_TCP_DO),
        ("mangle", CHAIN_TPROXY),
        ("mangle", CHAIN_TPROXY_DO),
    ] {
        run_cmd_ignore(&ipt, &["-t", tbl, "-F", ch]);
        run_cmd_ignore(&ipt, &["-t", tbl, "-X", ch]);
    }

    // IPv6 chains
    for _ in 0..4 {
        if !run_cmd_check(
            &ip6t,
            &["-t", "filter", "-D", "FORWARD", "-j", CHAIN_V6_BLOCK],
        ) {
            break;
        }
    }
    for _ in 0..4 {
        if !run_cmd_check(&ip6t, &["-t", "nat", "-D", "PREROUTING", "-j", CHAIN_DNS6]) {
            break;
        }
    }
    for _ in 0..4 {
        if !run_cmd_check(
            &ip6t,
            &["-t", "mangle", "-D", "PREROUTING", "-j", CHAIN_TPROXY6],
        ) {
            break;
        }
    }
    for (tbl, ch) in [
        ("filter", CHAIN_V6_BLOCK),
        ("nat", CHAIN_DNS6),
        ("mangle", CHAIN_TPROXY6),
        ("mangle", CHAIN_TPROXY6_DO),
    ] {
        run_cmd_ignore(&ip6t, &["-t", tbl, "-F", ch]);
        run_cmd_ignore(&ip6t, &["-t", tbl, "-X", ch]);
    }

    // Policy routing rule & table 118 (IPv4 & IPv6) + optional repeater outbound rule (pref 112)
    for pref in [RULE_PREF_TPROXY, RULE_PREF_REPEATER_OUTBOUND] {
        for _ in 0..4 {
            if !run_cmd_check(&ip, &["rule", "del", "pref", pref]) {
                break;
            }
        }
    }
    run_cmd_ignore(&ip, &["route", "flush", "table", ROUTE_TABLE]);
    for pref in [RULE_PREF_TPROXY, RULE_PREF_REPEATER_OUTBOUND] {
        for _ in 0..4 {
            if !run_cmd_check(&ip, &["-6", "rule", "del", "pref", pref]) {
                break;
            }
        }
    }
    run_cmd_ignore(&ip, &["-6", "route", "flush", "table", ROUTE_TABLE]);
}

/// Applies isolated `ZWRT_CAT_*` chains and policy routing table `118`.
/// Non-selected LAN clients never hit any intercept rule and stay on native IPA/SFE.
fn apply_firewall(cfg: &Config) -> Result<(), String> {
    teardown_firewall();

    let only_selected = cfg.route_mode != ROUTE_MODE_ALL_EXCEPT_SELECTED;
    if only_selected && cfg.proxy_clients.is_empty() {
        // Nothing to intercept — keep 100% of clients on pure IPA hardware offload.
        return Ok(());
    }

    let ipt = iptables_bin();
    let ip6t = ip6tables_bin();
    let ip = ip_bin();
    let dns_port_s = DNS_PORT.to_string();
    let redir_port_s = REDIR_PORT.to_string();
    let tproxy_port_s = TPROXY_PORT.to_string();

    let use_redir_tcp = matches!(cfg.proxy_mode.as_str(), PROXY_MODE_MIXED | PROXY_MODE_REDIR);
    let use_tproxy_udp = matches!(cfg.proxy_mode.as_str(), PROXY_MODE_MIXED | PROXY_MODE_TPROXY);
    let use_tproxy_tcp = cfg.proxy_mode == PROXY_MODE_TPROXY;
    let need_tproxy_v4 = use_tproxy_udp || use_tproxy_tcp;

    // 1. Policy routing table 118 for TPROXY (pref 95 < Repeater 100..115)
    if need_tproxy_v4 {
        run_cmd_ok(
            &ip,
            &[
                "rule",
                "add",
                "pref",
                RULE_PREF_TPROXY,
                "fwmark",
                TPROXY_FWMARK,
                "lookup",
                ROUTE_TABLE,
            ],
        )?;
        run_cmd_ok(
            &ip,
            &[
                "route",
                "replace",
                "local",
                "0.0.0.0/0",
                "dev",
                "lo",
                "table",
                ROUTE_TABLE,
            ],
        )?;
    }

    // 1b. Optional repeater-preferred outbound rule for core's own sockets (routing-mark 7894).
    // Placed at pref 112 (after LAN pref 100 and STA subnet pref 105): when Wi-Fi repeater is
    // connected, table 108 holds the upstream Wi-Fi default route; when disconnected, table 108
    // is flushed and Linux automatically falls through to cellular `main` without blackholing.
    if cfg.prefer_repeater_outbound {
        let mark_s = CORE_ROUTING_MARK.to_string();
        let _ = run_cmd_ok(
            &ip,
            &[
                "rule",
                "add",
                "pref",
                RULE_PREF_REPEATER_OUTBOUND,
                "fwmark",
                &mark_s,
                "lookup",
                REPEATER_ROUTE_TABLE,
            ],
        );
        if cfg.ipv6_proxy {
            let _ = run_cmd_ok(
                &ip,
                &[
                    "-6",
                    "rule",
                    "add",
                    "pref",
                    RULE_PREF_REPEATER_OUTBOUND,
                    "fwmark",
                    &mark_s,
                    "lookup",
                    REPEATER_ROUTE_TABLE,
                ],
            );
        }
    }

    // 2. DNS hijack chain (nat PREROUTING -> ZWRT_CAT_DNS, matched MACs only)
    if cfg.hijack_dns {
        run_cmd_ok(&ipt, &["-t", "nat", "-N", CHAIN_DNS])?;
        if only_selected {
            for c in &cfg.proxy_clients {
                for proto in ["udp", "tcp"] {
                    run_cmd_ok(
                        &ipt,
                        &[
                            "-t",
                            "nat",
                            "-A",
                            CHAIN_DNS,
                            "-i",
                            LAN_BRIDGE,
                            "-m",
                            "mac",
                            "--mac-source",
                            &c.mac,
                            "-p",
                            proto,
                            "--dport",
                            "53",
                            "-j",
                            "REDIRECT",
                            "--to-ports",
                            &dns_port_s,
                        ],
                    )?;
                }
            }
        } else {
            for c in &cfg.proxy_clients {
                run_cmd_ok(
                    &ipt,
                    &[
                        "-t",
                        "nat",
                        "-A",
                        CHAIN_DNS,
                        "-i",
                        LAN_BRIDGE,
                        "-m",
                        "mac",
                        "--mac-source",
                        &c.mac,
                        "-j",
                        "RETURN",
                    ],
                )?;
            }
            for proto in ["udp", "tcp"] {
                run_cmd_ok(
                    &ipt,
                    &[
                        "-t",
                        "nat",
                        "-A",
                        CHAIN_DNS,
                        "-i",
                        LAN_BRIDGE,
                        "-p",
                        proto,
                        "--dport",
                        "53",
                        "-j",
                        "REDIRECT",
                        "--to-ports",
                        &dns_port_s,
                    ],
                )?;
            }
        }
        run_cmd_ok(&ipt, &["-t", "nat", "-I", "PREROUTING", "1", "-j", CHAIN_DNS])?;
    }

    // 3. TCP REDIRECT chain (mixed / redir mode)
    if use_redir_tcp {
        run_cmd_ok(&ipt, &["-t", "nat", "-N", CHAIN_TCP_DO])?;
        for cidr in BYPASS_CIDRS_V4 {
            run_cmd_ok(
                &ipt,
                &["-t", "nat", "-A", CHAIN_TCP_DO, "-d", cidr, "-j", "RETURN"],
            )?;
        }
        run_cmd_ok(
            &ipt,
            &[
                "-t",
                "nat",
                "-A",
                CHAIN_TCP_DO,
                "-p",
                "tcp",
                "-j",
                "REDIRECT",
                "--to-ports",
                &redir_port_s,
            ],
        )?;

        run_cmd_ok(&ipt, &["-t", "nat", "-N", CHAIN_TCP])?;
        if only_selected {
            for c in &cfg.proxy_clients {
                run_cmd_ok(
                    &ipt,
                    &[
                        "-t",
                        "nat",
                        "-A",
                        CHAIN_TCP,
                        "-i",
                        LAN_BRIDGE,
                        "-p",
                        "tcp",
                        "-m",
                        "mac",
                        "--mac-source",
                        &c.mac,
                        "-j",
                        CHAIN_TCP_DO,
                    ],
                )?;
            }
        } else {
            for c in &cfg.proxy_clients {
                run_cmd_ok(
                    &ipt,
                    &[
                        "-t",
                        "nat",
                        "-A",
                        CHAIN_TCP,
                        "-i",
                        LAN_BRIDGE,
                        "-m",
                        "mac",
                        "--mac-source",
                        &c.mac,
                        "-j",
                        "RETURN",
                    ],
                )?;
            }
            run_cmd_ok(
                &ipt,
                &[
                    "-t",
                    "nat",
                    "-A",
                    CHAIN_TCP,
                    "-i",
                    LAN_BRIDGE,
                    "-p",
                    "tcp",
                    "-j",
                    CHAIN_TCP_DO,
                ],
            )?;
        }
        let pos = if cfg.hijack_dns { "2" } else { "1" };
        run_cmd_ok(&ipt, &["-t", "nat", "-I", "PREROUTING", pos, "-j", CHAIN_TCP])?;
    }

    // 4. TPROXY chain (UDP in mixed mode; TCP+UDP in tproxy mode)
    if need_tproxy_v4 {
        run_cmd_ok(&ipt, &["-t", "mangle", "-N", CHAIN_TPROXY_DO])?;
        for cidr in BYPASS_CIDRS_V4 {
            run_cmd_ok(
                &ipt,
                &["-t", "mangle", "-A", CHAIN_TPROXY_DO, "-d", cidr, "-j", "RETURN"],
            )?;
        }
        if cfg.hijack_dns {
            run_cmd_ok(
                &ipt,
                &[
                    "-t",
                    "mangle",
                    "-A",
                    CHAIN_TPROXY_DO,
                    "-p",
                    "udp",
                    "--dport",
                    "53",
                    "-j",
                    "RETURN",
                ],
            )?;
            run_cmd_ok(
                &ipt,
                &[
                    "-t",
                    "mangle",
                    "-A",
                    CHAIN_TPROXY_DO,
                    "-p",
                    "tcp",
                    "--dport",
                    "53",
                    "-j",
                    "RETURN",
                ],
            )?;
        }
        if use_tproxy_tcp {
            run_cmd_ok(
                &ipt,
                &[
                    "-t",
                    "mangle",
                    "-A",
                    CHAIN_TPROXY_DO,
                    "-p",
                    "tcp",
                    "-j",
                    "TPROXY",
                    "--on-port",
                    &tproxy_port_s,
                    "--tproxy-mark",
                    TPROXY_FWMARK,
                ],
            )?;
        }
        if use_tproxy_udp {
            run_cmd_ok(
                &ipt,
                &[
                    "-t",
                    "mangle",
                    "-A",
                    CHAIN_TPROXY_DO,
                    "-p",
                    "udp",
                    "-j",
                    "TPROXY",
                    "--on-port",
                    &tproxy_port_s,
                    "--tproxy-mark",
                    TPROXY_FWMARK,
                ],
            )?;
        }

        run_cmd_ok(&ipt, &["-t", "mangle", "-N", CHAIN_TPROXY])?;
        if only_selected {
            for c in &cfg.proxy_clients {
                run_cmd_ok(
                    &ipt,
                    &[
                        "-t",
                        "mangle",
                        "-A",
                        CHAIN_TPROXY,
                        "-i",
                        LAN_BRIDGE,
                        "-m",
                        "mac",
                        "--mac-source",
                        &c.mac,
                        "-j",
                        CHAIN_TPROXY_DO,
                    ],
                )?;
            }
        } else {
            for c in &cfg.proxy_clients {
                run_cmd_ok(
                    &ipt,
                    &[
                        "-t",
                        "mangle",
                        "-A",
                        CHAIN_TPROXY,
                        "-i",
                        LAN_BRIDGE,
                        "-m",
                        "mac",
                        "--mac-source",
                        &c.mac,
                        "-j",
                        "RETURN",
                    ],
                )?;
            }
            run_cmd_ok(
                &ipt,
                &[
                    "-t",
                    "mangle",
                    "-A",
                    CHAIN_TPROXY,
                    "-i",
                    LAN_BRIDGE,
                    "-j",
                    CHAIN_TPROXY_DO,
                ],
            )?;
        }
        run_cmd_ok(
            &ipt,
            &["-t", "mangle", "-I", "PREROUTING", "1", "-j", CHAIN_TPROXY],
        )?;
    }

    // 5. IPv6 handling (strictly scoped to proxied MACs; never touches non-proxied clients' native 5G IPv6!)
    if cfg.ipv6_proxy {
        // Best-effort IPv6 TPROXY + DNS6
        let _ = run_cmd_ok(
            &ip,
            &[
                "-6",
                "rule",
                "add",
                "pref",
                RULE_PREF_TPROXY,
                "fwmark",
                TPROXY_FWMARK,
                "lookup",
                ROUTE_TABLE,
            ],
        );
        let _ = run_cmd_ok(
            &ip,
            &[
                "-6",
                "route",
                "replace",
                "local",
                "::/0",
                "dev",
                "lo",
                "table",
                ROUTE_TABLE,
            ],
        );
        if cfg.hijack_dns && run_cmd_ok(&ip6t, &["-t", "nat", "-N", CHAIN_DNS6]).is_ok() {
            if only_selected {
                for c in &cfg.proxy_clients {
                    for proto in ["udp", "tcp"] {
                        run_cmd_ignore(
                            &ip6t,
                            &[
                                "-t",
                                "nat",
                                "-A",
                                CHAIN_DNS6,
                                "-i",
                                LAN_BRIDGE,
                                "-m",
                                "mac",
                                "--mac-source",
                                &c.mac,
                                "-p",
                                proto,
                                "--dport",
                                "53",
                                "-j",
                                "REDIRECT",
                                "--to-ports",
                                &dns_port_s,
                            ],
                        );
                    }
                }
            } else {
                for c in &cfg.proxy_clients {
                    run_cmd_ignore(
                        &ip6t,
                        &[
                            "-t",
                            "nat",
                            "-A",
                            CHAIN_DNS6,
                            "-i",
                            LAN_BRIDGE,
                            "-m",
                            "mac",
                            "--mac-source",
                            &c.mac,
                            "-j",
                            "RETURN",
                        ],
                    );
                }
                for proto in ["udp", "tcp"] {
                    run_cmd_ignore(
                        &ip6t,
                        &[
                            "-t",
                            "nat",
                            "-A",
                            CHAIN_DNS6,
                            "-i",
                            LAN_BRIDGE,
                            "-p",
                            proto,
                            "--dport",
                            "53",
                            "-j",
                            "REDIRECT",
                            "--to-ports",
                            &dns_port_s,
                        ],
                    );
                }
            }
            run_cmd_ignore(&ip6t, &["-t", "nat", "-I", "PREROUTING", "1", "-j", CHAIN_DNS6]);
        }
        if run_cmd_ok(&ip6t, &["-t", "mangle", "-N", CHAIN_TPROXY6_DO]).is_ok()
            && run_cmd_ok(&ip6t, &["-t", "mangle", "-N", CHAIN_TPROXY6]).is_ok()
        {
            for cidr in BYPASS_CIDRS_V6 {
                run_cmd_ignore(
                    &ip6t,
                    &["-t", "mangle", "-A", CHAIN_TPROXY6_DO, "-d", cidr, "-j", "RETURN"],
                );
            }
            for proto in ["tcp", "udp"] {
                if cfg.hijack_dns {
                    run_cmd_ignore(
                        &ip6t,
                        &[
                            "-t",
                            "mangle",
                            "-A",
                            CHAIN_TPROXY6_DO,
                            "-p",
                            proto,
                            "--dport",
                            "53",
                            "-j",
                            "RETURN",
                        ],
                    );
                }
                run_cmd_ignore(
                    &ip6t,
                    &[
                        "-t",
                        "mangle",
                        "-A",
                        CHAIN_TPROXY6_DO,
                        "-p",
                        proto,
                        "-j",
                        "TPROXY",
                        "--on-port",
                        &tproxy_port_s,
                        "--tproxy-mark",
                        TPROXY_FWMARK,
                    ],
                );
            }
            if only_selected {
                for c in &cfg.proxy_clients {
                    run_cmd_ignore(
                        &ip6t,
                        &[
                            "-t",
                            "mangle",
                            "-A",
                            CHAIN_TPROXY6,
                            "-i",
                            LAN_BRIDGE,
                            "-m",
                            "mac",
                            "--mac-source",
                            &c.mac,
                            "-j",
                            CHAIN_TPROXY6_DO,
                        ],
                    );
                }
            } else {
                for c in &cfg.proxy_clients {
                    run_cmd_ignore(
                        &ip6t,
                        &[
                            "-t",
                            "mangle",
                            "-A",
                            CHAIN_TPROXY6,
                            "-i",
                            LAN_BRIDGE,
                            "-m",
                            "mac",
                            "--mac-source",
                            &c.mac,
                            "-j",
                            "RETURN",
                        ],
                    );
                }
                run_cmd_ignore(
                    &ip6t,
                    &[
                        "-t",
                        "mangle",
                        "-A",
                        CHAIN_TPROXY6,
                        "-i",
                        LAN_BRIDGE,
                        "-j",
                        CHAIN_TPROXY6_DO,
                    ],
                );
            }
            run_cmd_ignore(
                &ip6t,
                &["-t", "mangle", "-I", "PREROUTING", "1", "-j", CHAIN_TPROXY6],
            );
        }
    } else if cfg.block_ipv6_leak {
        // Prevent proxied clients from leaking IPv6 directly to cellular while
        // keeping non-proxied clients' IPv6 + IPA completely intact.
        if run_cmd_ok(&ip6t, &["-t", "filter", "-N", CHAIN_V6_BLOCK]).is_ok() {
            if only_selected {
                for c in &cfg.proxy_clients {
                    run_cmd_ignore(
                        &ip6t,
                        &[
                            "-t",
                            "filter",
                            "-A",
                            CHAIN_V6_BLOCK,
                            "-i",
                            LAN_BRIDGE,
                            "-m",
                            "mac",
                            "--mac-source",
                            &c.mac,
                            "-j",
                            "REJECT",
                        ],
                    );
                }
            } else {
                for c in &cfg.proxy_clients {
                    run_cmd_ignore(
                        &ip6t,
                        &[
                            "-t",
                            "filter",
                            "-A",
                            CHAIN_V6_BLOCK,
                            "-i",
                            LAN_BRIDGE,
                            "-m",
                            "mac",
                            "--mac-source",
                            &c.mac,
                            "-j",
                            "RETURN",
                        ],
                    );
                }
                run_cmd_ignore(
                    &ip6t,
                    &[
                        "-t",
                        "filter",
                        "-A",
                        CHAIN_V6_BLOCK,
                        "-i",
                        LAN_BRIDGE,
                        "-j",
                        "REJECT",
                    ],
                );
            }
            run_cmd_ignore(
                &ip6t,
                &["-t", "filter", "-I", "FORWARD", "1", "-j", CHAIN_V6_BLOCK],
            );
        }
    }

    Ok(())
}

fn nat_prerouting_cat_dns_precedes_adblock(rules_output: &str) -> bool {
    let mut cat_pos: Option<usize> = None;
    let mut adblock_pos: Option<usize> = None;
    let mut idx = 0usize;
    for line in rules_output.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("-A PREROUTING ") {
            continue;
        }
        if cat_pos.is_none() && trimmed.contains("-j ZWRT_CAT_DNS") {
            cat_pos = Some(idx);
        }
        if adblock_pos.is_none() && trimmed.contains("-j ZWRT_ADBLOCK_NAT") {
            adblock_pos = Some(idx);
        }
        idx += 1;
    }
    match (cat_pos, adblock_pos) {
        (Some(c), Some(a)) => c < a,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

fn ip_rule_pref_present(ip: &str, pref: &str) -> bool {
    let prefix = format!("{pref}:");
    Command::new(ip)
        .args(["rule", "show"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.trim_start().starts_with(&prefix))
        })
}

fn firewall_rules_present(cfg: &Config) -> bool {
    let only_selected = cfg.route_mode != ROUTE_MODE_ALL_EXCEPT_SELECTED;
    if only_selected && cfg.proxy_clients.is_empty() {
        return true;
    }
    let ipt = iptables_bin();
    let ip = ip_bin();
    let use_redir_tcp = matches!(cfg.proxy_mode.as_str(), PROXY_MODE_MIXED | PROXY_MODE_REDIR);
    let need_tproxy = matches!(cfg.proxy_mode.as_str(), PROXY_MODE_MIXED | PROXY_MODE_TPROXY);
    if cfg.hijack_dns {
        let ok = Command::new(&ipt)
            .args(["-t", "nat", "-S", "PREROUTING"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .is_some_and(|o| {
                nat_prerouting_cat_dns_precedes_adblock(&String::from_utf8_lossy(&o.stdout))
            });
        if !ok {
            return false;
        }
    }
    if use_redir_tcp && !run_cmd_check(&ipt, &["-t", "nat", "-C", "PREROUTING", "-j", CHAIN_TCP]) {
        return false;
    }
    if need_tproxy
        && (!run_cmd_check(
            &ipt,
            &["-t", "mangle", "-C", "PREROUTING", "-j", CHAIN_TPROXY],
        ) || !ip_rule_pref_present(&ip, RULE_PREF_TPROXY))
    {
        return false;
    }
    if cfg.prefer_repeater_outbound && !ip_rule_pref_present(&ip, RULE_PREF_REPEATER_OUTBOUND) {
        return false;
    }
    true
}

impl Store {
    pub fn load(data_dir: &Path) -> Self {
        let cfg_path = data_dir.join(CONFIG_FILE);
        let config = fs::read_to_string(&cfg_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Config>(&s).ok())
            .unwrap_or_default();
        Self {
            data_dir: data_dir.to_owned(),
            config,
            controller_secret: random_hex(16),
            child: None,
            started_at: None,
            last_error: String::new(),
            restart_failures: 0,
            next_retry_at: None,
            firewall_active: false,
            cached_core_meta: None,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    pub fn rule_mode(&self) -> String {
        self.config.rule_mode.clone()
    }

    pub fn controller_endpoint(&self) -> (String, String) {
        (
            format!("http://127.0.0.1:{CONTROLLER_PORT}"),
            self.controller_secret.clone(),
        )
    }

    pub fn selected_groups(&self) -> BTreeMap<String, String> {
        self.config.selected_groups.clone()
    }

    pub fn cat_dir(&self) -> PathBuf {
        self.data_dir.join(CAT_SUBDIR)
    }

    pub fn core_path(&self) -> PathBuf {
        self.cat_dir().join(CORE_FILENAME)
    }

    pub fn core_gz_path(&self) -> PathBuf {
        self.cat_dir().join(CORE_GZ_FILENAME)
    }

    pub fn core_ver_path(&self) -> PathBuf {
        self.cat_dir().join(CORE_VER_FILENAME)
    }

    pub fn has_core(&self) -> bool {
        self.core_path().is_file() || self.core_gz_path().is_file()
    }

    pub fn yaml_path(&self) -> PathBuf {
        self.cat_dir().join(USER_YAML_FILENAME)
    }

    pub fn data_files_dir(&self) -> PathBuf {
        self.cat_dir().join(DATA_SUBDIR)
    }

    fn save_config(&self) -> Result<(), String> {
        let raw = serde_json::to_vec_pretty(&self.config).map_err(|e| e.to_string())?;
        atomic_write_file(&self.data_dir.join(CONFIG_FILE), &raw, 0o600)
    }

    pub fn core_info(&mut self) -> CoreInfo {
        let (p, compressed) = if self.core_path().is_file() {
            (self.core_path(), false)
        } else if self.core_gz_path().is_file() {
            (self.core_gz_path(), true)
        } else {
            self.cached_core_meta = None;
            return CoreInfo::default();
        };
        let Ok(meta) = fs::metadata(&p) else {
            self.cached_core_meta = None;
            return CoreInfo::default();
        };
        if !meta.is_file() || meta.len() == 0 {
            self.cached_core_meta = None;
            return CoreInfo::default();
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let bytes = meta.len();
        let (sha256, version) = match &self.cached_core_meta {
            Some((cm, cb, hash, ver)) if *cm == mtime && *cb == bytes => {
                (hash.clone(), ver.clone())
            }
            _ => {
                let hash = sha256_file(&p);
                let ver = fs::read_to_string(self.core_ver_path())
                    .ok()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| {
                        if compressed {
                            "已安装".to_owned()
                        } else {
                            probe_core_version(&p)
                        }
                    });
                self.cached_core_meta = Some((mtime, bytes, hash.clone(), ver.clone()));
                (hash, ver)
            }
        };
        CoreInfo {
            installed: true,
            compressed,
            bytes,
            sha256,
            version,
        }
    }

    pub fn list_data_files(&self) -> Vec<DataFileInfo> {
        let dir = self.data_files_dir();
        let Ok(rd) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut by_name: BTreeMap<String, DataFileInfo> = BTreeMap::new();
        for entry in rd.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let Some(raw_name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if raw_name.contains(".tmp-") {
                continue;
            }
            let (name, compressed) = if let Some(base) = raw_name.strip_suffix(".gz") {
                if base.is_empty() {
                    continue;
                }
                (base.to_owned(), true)
            } else {
                (raw_name, false)
            };
            let updated_at = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let info = DataFileInfo {
                name: name.clone(),
                bytes: meta.len(),
                updated_at,
                compressed,
            };
            // Prefer compressed entry if both somehow exist
            match by_name.get(&name) {
                Some(prev) if prev.compressed && !info.compressed => {}
                _ => {
                    by_name.insert(name, info);
                }
            }
        }
        by_name.into_values().collect()
    }

    pub fn read_user_yaml(&self) -> Option<String> {
        fs::read_to_string(self.yaml_path()).ok()
    }

    pub fn save_user_yaml(
        &mut self,
        raw: &[u8],
        sub_url: Option<String>,
        sub_name: Option<String>,
        sub_ua: Option<String>,
    ) -> Result<Value, String> {
        let decoded = decode_and_validate_yaml(raw)?;
        atomic_write_file(&self.yaml_path(), decoded.as_bytes(), 0o600)?;
        if let Some(u) = sub_url {
            self.config.subscription_url = validate_http_url(&u)?;
            self.config.subscription_updated_at = now_unix();
        }
        if let Some(n) = sub_name {
            self.config.subscription_name = n.trim().chars().take(64).collect();
        }
        if let Some(ua) = sub_ua {
            self.config.subscription_ua = ua.trim().chars().take(128).collect();
        }
        self.save_config()?;
        if self.config.enabled {
            self.restart_core_and_firewall()?;
        }
        Ok(self.status_json())
    }

    pub fn install_prepared_core(&mut self, prepared: &PreparedCore) -> Result<Value, String> {
        let was_running = self.running_pid().is_some();
        if was_running {
            self.stop_runtime_only();
        }
        let cat_dir = self.cat_dir();
        fs::create_dir_all(&cat_dir).map_err(|e| format!("创建核心目录失败: {e}"))?;
        let existing_size = fs::metadata(self.core_path())
            .map(|m| m.len())
            .unwrap_or(0)
            + fs::metadata(self.core_gz_path())
                .map(|m| m.len())
                .unwrap_or(0);
        let _ = crate::u50_sys::ensure_u50_cache_wipe_guard(&self.data_dir);
        check_storage_headroom(&self.data_dir, &cat_dir, prepared.payload_bytes, existing_size)?;

        let target_path = if prepared.compressed {
            let _ = fs::remove_file(self.core_path());
            self.core_gz_path()
        } else {
            let _ = fs::remove_file(self.core_gz_path());
            self.core_path()
        };
        let mode = if prepared.compressed { 0o644 } else { 0o755 };
        let tmp_dst = target_path.with_extension(format!("tmp-{}", random_hex(4)));
        fs::copy(&prepared.payload_path, &tmp_dst).map_err(|e| format!("写入核心文件失败: {e}"))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(&tmp_dst, fs::Permissions::from_mode(mode));
        fs::rename(&tmp_dst, &target_path).map_err(|e| {
            let _ = fs::remove_file(&tmp_dst);
            format!("替换核心文件失败: {e}")
        })?;

        if !prepared.version.is_empty() {
            let _ = atomic_write_file(&self.core_ver_path(), prepared.version.as_bytes(), 0o644);
        } else {
            let _ = fs::remove_file(self.core_ver_path());
        }
        self.cached_core_meta = None;
        self.last_error.clear();
        self.restart_failures = 0;
        self.next_retry_at = None;
        let _ = crate::u50_sys::ensure_u50_cache_wipe_guard(&self.data_dir);
        if self.config.enabled && self.yaml_path().is_file() {
            if let Err(err) = self.start_core_and_firewall() {
                self.last_error = err.clone();
                return Err(err);
            }
        }
        Ok(self.status_json())
    }

    pub fn remove_core(&mut self) -> Result<Value, String> {
        self.config.enabled = false;
        self.stop_runtime_only();
        let _ = fs::remove_file(self.core_path());
        let _ = fs::remove_file(self.core_gz_path());
        let _ = fs::remove_file(self.core_ver_path());
        let _ = fs::remove_file(RUNTIME_CORE);
        self.cached_core_meta = None;
        self.last_error.clear();
        self.save_config()?;
        Ok(self.status_json())
    }

    pub fn save_data_file(&mut self, name: &str, bytes: &[u8]) -> Result<Value, String> {
        let safe = validate_data_filename(name)?;
        if bytes.is_empty() {
            return Err("数据文件内容为空".to_owned());
        }
        if bytes.len() > MAX_DATA_UPLOAD_BYTES {
            return Err("数据文件超过 32 MiB 限制".to_owned());
        }
        let dir = self.data_files_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
        let raw_target = dir.join(&safe);
        let gz_target = dir.join(format!("{safe}.gz"));
        let existing = fs::metadata(&raw_target).map(|m| m.len()).unwrap_or(0)
            + fs::metadata(&gz_target).map(|m| m.len()).unwrap_or(0);

        let _ = crate::u50_sys::ensure_u50_cache_wipe_guard(&self.data_dir);
        // Compress rule databases >= 128 KiB to save /cache flash (especially U50 Pro's
        // 35% /cache threshold), decompressing into /tmp/zwrt-cat on startup.
        let mut stored_compressed = false;
        if bytes.len() >= 128 * 1024 && !bytes.starts_with(&[0x1f, 0x8b]) {
            let tmp_dir = std::env::temp_dir();
            let tmp_in = tmp_dir.join(format!("zwrt-cat-data-in-{}", random_hex(6)));
            let tmp_gz = tmp_dir.join(format!("zwrt-cat-data-gz-{}", random_hex(6)));
            if fs::write(&tmp_in, bytes).is_ok() {
                if let Ok(gz_len) = gzip_compress_file(&tmp_in, &tmp_gz) {
                    if gz_len > 0 && gz_len < bytes.len() as u64 {
                        check_storage_headroom(&self.data_dir, &dir, gz_len, existing)?;
                        let tmp_dst = dir.join(format!("{safe}.gz.tmp-{}", random_hex(4)));
                        if fs::copy(&tmp_gz, &tmp_dst).is_ok() {
                            #[cfg(unix)]
                            let _ = fs::set_permissions(&tmp_dst, fs::Permissions::from_mode(0o644));
                            if fs::rename(&tmp_dst, &gz_target).is_ok() {
                                let _ = fs::remove_file(&raw_target);
                                stored_compressed = true;
                            } else {
                                let _ = fs::remove_file(&tmp_dst);
                            }
                        }
                    }
                }
            }
            let _ = fs::remove_file(&tmp_in);
            let _ = fs::remove_file(&tmp_gz);
        }

        if !stored_compressed {
            check_storage_headroom(&self.data_dir, &dir, bytes.len() as u64, existing)?;
            atomic_write_file(&raw_target, bytes, 0o644)?;
            let _ = fs::remove_file(&gz_target);
        }

        let _ = crate::u50_sys::ensure_u50_cache_wipe_guard(&self.data_dir);
        if self.running_pid().is_some() {
            let _ = self.link_data_files_into_runtime();
        }
        Ok(self.status_json())
    }

    pub fn delete_data_file(&mut self, name: &str) -> Result<Value, String> {
        let safe = validate_data_filename(name)?;
        let _ = fs::remove_file(self.data_files_dir().join(&safe));
        let _ = fs::remove_file(self.data_files_dir().join(format!("{safe}.gz")));
        let _ = fs::remove_file(Path::new(RUNTIME_DIR).join(&safe));
        if let Some(alias) = data_file_alias(&safe) {
            let _ = fs::remove_file(Path::new(RUNTIME_DIR).join(alias));
        }
        Ok(self.status_json())
    }

    pub fn set_rule_mode(&mut self, mode: &str) -> Result<(), String> {
        let m = match mode {
            RULE_MODE_RULE => RULE_MODE_RULE,
            RULE_MODE_GLOBAL => RULE_MODE_GLOBAL,
            RULE_MODE_DIRECT => RULE_MODE_DIRECT,
            _ => return Err("运行模式仅支持 rule / global / direct".to_owned()),
        };
        self.config.rule_mode = m.to_owned();
        self.save_config()
    }

    pub fn remember_group_selection(&mut self, group: &str, proxy: &str) -> Result<(), String> {
        let g = group.trim();
        let p = proxy.trim();
        if g.is_empty() || p.is_empty() || g.len() > 128 || p.len() > 256 {
            return Err("策略组或节点名称无效".to_owned());
        }
        self.config.selected_groups.insert(g.to_owned(), p.to_owned());
        if self.config.selected_groups.len() > 64 {
            if let Some(first_key) = self.config.selected_groups.keys().next().cloned() {
                self.config.selected_groups.remove(&first_key);
            }
        }
        self.save_config()
    }

    pub fn running_pid(&mut self) -> Option<u32> {
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => {
                    self.child = None;
                    let _ = fs::remove_file(RUNTIME_PID);
                    return None;
                }
                Ok(None) => return Some(child.id()),
                Err(_) => {
                    self.child = None;
                }
            }
        }
        let pid = read_pid_file()?;
        if pid_alive(pid) { Some(pid) } else { None }
    }

    pub fn read_recent_logs(&self, max_lines: usize) -> Vec<String> {
        trim_log_file_if_oversized(
            Path::new(RUNTIME_LOG),
            MAX_RUNTIME_LOG_BYTES,
            KEEP_RUNTIME_LOG_BYTES,
        );
        let Ok(text) = fs::read_to_string(RUNTIME_LOG) else {
            return Vec::new();
        };
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        let start = lines.len().saturating_sub(max_lines);
        lines[start..].to_vec()
    }

    fn link_data_files_into_runtime(&self) -> Result<(), String> {
        fs::create_dir_all(RUNTIME_DIR).map_err(|e| format!("创建运行目录失败: {e}"))?;
        let data_dir = self.data_files_dir();
        if let Ok(rd) = fs::read_dir(&data_dir) {
            for entry in rd.flatten() {
                let src = entry.path();
                if !src.is_file() {
                    continue;
                }
                let Some(raw_name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if raw_name.contains(".tmp-") {
                    continue;
                }
                let (runtime_name, is_gz) = if let Some(base) = raw_name.strip_suffix(".gz") {
                    if base.is_empty() {
                        continue;
                    }
                    (base.to_owned(), true)
                } else {
                    (raw_name, false)
                };
                let dst = Path::new(RUNTIME_DIR).join(&runtime_name);
                if is_gz {
                    let src_mtime = fs::metadata(&src).and_then(|m| m.modified()).ok();
                    let up_to_date = fs::symlink_metadata(&dst)
                        .ok()
                        .filter(|m| m.file_type().is_file() && m.len() > 0)
                        .and_then(|m| m.modified().ok())
                        .is_some_and(|dm| src_mtime.is_none_or(|sm| dm >= sm));
                    if !up_to_date {
                        let tmp = Path::new(RUNTIME_DIR)
                            .join(format!("{runtime_name}.tmp-{}", random_hex(4)));
                        if gzip_decompress_to_file(&src, &tmp).is_ok() {
                            #[cfg(unix)]
                            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644));
                            let _ = fs::remove_file(&dst);
                            if fs::rename(&tmp, &dst).is_err() {
                                let _ = fs::remove_file(&tmp);
                            }
                        } else {
                            let _ = fs::remove_file(&tmp);
                        }
                    }
                } else {
                    let _ = fs::remove_file(&dst);
                    #[cfg(unix)]
                    let _ = symlink(&src, &dst);
                }
                // Provide common case-sensitive filename aliases in /tmp/zwrt-cat so any YAML finds them
                if let Some(a) = data_file_alias(&runtime_name) {
                    let adst = Path::new(RUNTIME_DIR).join(a);
                    let _ = fs::remove_file(&adst);
                    #[cfg(unix)]
                    let _ = symlink(&dst, &adst);
                }
            }
        }
        Ok(())
    }

    fn prepare_exec_core_path(&self) -> Result<PathBuf, String> {
        if self.core_path().is_file() {
            return Ok(self.core_path());
        }
        let gz = self.core_gz_path();
        if !gz.is_file() {
            return Err("尚未安装养猫核心，请先选择预置源下载或上传 ARMv7 核心".to_owned());
        }
        fs::create_dir_all(RUNTIME_DIR).map_err(|e| format!("创建运行目录失败: {e}"))?;
        let tmp_exec = PathBuf::from(format!("{RUNTIME_CORE}.tmp-{}", random_hex(4)));
        gzip_decompress_to_file(&gz, &tmp_exec)?;
        let head = read_first_bytes(&tmp_exec, 64)?;
        validate_arm32_elf(&head)?;
        #[cfg(unix)]
        let _ = fs::set_permissions(&tmp_exec, fs::Permissions::from_mode(0o755));
        let exec_path = PathBuf::from(RUNTIME_CORE);
        fs::rename(&tmp_exec, &exec_path).map_err(|e| {
            let _ = fs::remove_file(&tmp_exec);
            format!("准备运行核心失败: {e}")
        })?;
        Ok(exec_path)
    }

    fn start_core_and_firewall(&mut self) -> Result<(), String> {
        if !self.has_core() {
            return Err("尚未安装养猫核心，请先选择预置源下载或上传 ARMv7 核心".to_owned());
        }
        let user_yaml = fs::read_to_string(self.yaml_path())
            .map_err(|_| "尚未配置 YAML 规则文件，请先导入订阅或上传配置".to_owned())?;

        self.stop_runtime_only();
        self.link_data_files_into_runtime()?;
        let core = self.prepare_exec_core_path()?;

        // Rotate a fresh secret per start
        self.controller_secret = random_hex(16);
        let runtime_yaml = build_runtime_yaml(&user_yaml, &self.config, &self.controller_secret);
        atomic_write_file(Path::new(RUNTIME_YAML), runtime_yaml.as_bytes(), 0o600)?;

        // Truncate fresh on start, then open with O_APPEND so in-place log trimming
        // in reconcile() keeps writing to the same inode with zero sparse holes.
        let _ = fs::write(RUNTIME_LOG, b"");
        let log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(RUNTIME_LOG)
            .map_err(|e| format!("创建日志文件失败: {e}"))?;
        let log_err = log_file
            .try_clone()
            .map_err(|e| format!("复制日志句柄失败: {e}"))?;

        let mut cmd = Command::new(&core);
        cmd.args(["-d", RUNTIME_DIR, "-f", RUNTIME_YAML])
            .env("GOGC", "200")
            .env("GOMEMLIMIT", "128MiB")
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(log_err));

        let mut child = cmd.spawn().map_err(|e| format!("启动养猫核心失败: {e}"))?;
        let pid = child.id();
        let _ = atomic_write_file(Path::new(RUNTIME_PID), format!("{pid}\n").as_bytes(), 0o600);

        // Wait briefly to catch immediate config syntax errors before inserting firewall rules!
        std::thread::sleep(Duration::from_millis(650));
        let exited = matches!(child.try_wait(), Ok(Some(_)));
        if exited || !pid_alive(pid) {
            let _ = child.wait();
            let tail = self.read_recent_logs(6).join(" | ");
            let _ = fs::remove_file(RUNTIME_PID);
            return Err(if tail.is_empty() {
                "养猫核心启动后立即退出，请检查核心版本与 YAML 配置".to_owned()
            } else {
                format!("养猫核心启动失败：{tail}")
            });
        }

        if let Err(err) = apply_firewall(&self.config) {
            kill_pid(pid);
            let _ = child.wait();
            let _ = fs::remove_file(RUNTIME_PID);
            teardown_firewall();
            return Err(format!("应用透明分流防火墙规则失败: {err}"));
        }

        self.child = Some(child);
        self.started_at = Some(now_unix());
        self.firewall_active = true;
        self.last_error.clear();
        self.restart_failures = 0;
        self.next_retry_at = None;
        Ok(())
    }

    fn stop_runtime_only(&mut self) {
        teardown_firewall();
        self.firewall_active = false;
        if let Some(mut child) = self.child.take() {
            let pid = child.id();
            kill_pid(pid);
            let _ = child.wait();
        }
        if let Some(pid) = read_pid_file() {
            kill_pid(pid);
        }
        let _ = fs::remove_file(RUNTIME_PID);
        self.started_at = None;
    }

    pub fn restart_core_and_firewall(&mut self) -> Result<Value, String> {
        if !self.config.enabled {
            self.stop_runtime_only();
            return Ok(self.status_json());
        }
        if let Err(err) = self.start_core_and_firewall() {
            self.last_error = err.clone();
            return Err(err);
        }
        Ok(self.status_json())
    }

    pub fn update_config(&mut self, input: UpdateInput) -> Result<Value, String> {
        let prev = self.config.clone();
        let mut next = self.config.clone();

        if let Some(v) = input.enabled {
            next.enabled = v;
        }
        if let Some(pm) = input.proxy_mode {
            match pm.as_str() {
                PROXY_MODE_MIXED | PROXY_MODE_REDIR | PROXY_MODE_TPROXY => next.proxy_mode = pm,
                _ => return Err("代理模式仅支持 mixed / redir / tproxy".to_owned()),
            }
        }
        if let Some(rm) = input.rule_mode {
            match rm.as_str() {
                RULE_MODE_RULE | RULE_MODE_GLOBAL | RULE_MODE_DIRECT => next.rule_mode = rm,
                _ => return Err("规则模式仅支持 rule / global / direct".to_owned()),
            }
        }
        if let Some(rtm) = input.route_mode {
            match rtm.as_str() {
                ROUTE_MODE_ONLY_SELECTED | ROUTE_MODE_ALL_EXCEPT_SELECTED => {
                    next.route_mode = rtm;
                }
                _ => return Err("分流模式仅支持 only_selected / all_except_selected".to_owned()),
            }
        }
        if let Some(clients) = input.proxy_clients {
            next.proxy_clients = sanitize_clients(clients)?;
        }
        if let Some(v) = input.block_ipv6_leak {
            next.block_ipv6_leak = v;
        }
        if let Some(v) = input.ipv6_proxy {
            next.ipv6_proxy = v;
        }
        if let Some(v) = input.hijack_dns {
            next.hijack_dns = v;
        }
        if let Some(v) = input.allow_lan_mixed {
            next.allow_lan_mixed = v;
        }
        if let Some(v) = input.prefer_repeater_outbound {
            next.prefer_repeater_outbound = v;
        }
        if let Some(u) = input.subscription_url {
            next.subscription_url = validate_http_url(&u)?;
        }
        if let Some(n) = input.subscription_name {
            next.subscription_name = n.trim().chars().take(64).collect();
        }
        if let Some(ua) = input.subscription_ua {
            next.subscription_ua = ua.trim().chars().take(128).collect();
        }

        let core_needs_restart = next.enabled
            && (self.running_pid().is_none()
                || next.ipv6_proxy != prev.ipv6_proxy
                || next.allow_lan_mixed != prev.allow_lan_mixed
                || next.rule_mode != prev.rule_mode);
        let fw_needs_update = next.enabled
            && (next.proxy_mode != prev.proxy_mode
                || next.route_mode != prev.route_mode
                || next.proxy_clients != prev.proxy_clients
                || next.block_ipv6_leak != prev.block_ipv6_leak
                || next.ipv6_proxy != prev.ipv6_proxy
                || next.hijack_dns != prev.hijack_dns
                || next.prefer_repeater_outbound != prev.prefer_repeater_outbound
                || !self.firewall_active);

        self.config = next;
        self.save_config()?;

        if !self.config.enabled {
            self.stop_runtime_only();
            self.last_error.clear();
            return Ok(self.status_json());
        }

        if core_needs_restart {
            if let Err(err) = self.start_core_and_firewall() {
                self.last_error = err.clone();
                return Err(err);
            }
        } else if fw_needs_update {
            // Hot-update iptables MAC split / DNS / IPv6 rules WITHOUT restarting core!
            if let Err(err) = apply_firewall(&self.config) {
                self.last_error = err.clone();
                return Err(err);
            }
            self.firewall_active = true;
            self.last_error.clear();
        }

        Ok(self.status_json())
    }

    pub fn apply_on_boot(&mut self) {
        if !self.config.enabled {
            teardown_firewall();
            return;
        }
        if !self.has_core() || !self.yaml_path().is_file() {
            return;
        }
        if let Err(err) = self.start_core_and_firewall() {
            self.last_error = err;
            self.restart_failures = 1;
            self.next_retry_at = Some(Instant::now() + Duration::from_secs(15));
        }
    }

    /// Periodic health check & firewall self-healing. Returns true if core was just restarted
    /// (so caller can re-apply persisted group selections via loopback controller).
    pub fn reconcile(&mut self) -> bool {
        let _ = crate::u50_sys::ensure_u50_cache_wipe_guard(&self.data_dir);
        if !self.config.enabled {
            return false;
        }
        if self.running_pid().is_none() {
            if let Some(until) = self.next_retry_at {
                if Instant::now() < until {
                    return false;
                }
            }
            if self.restart_failures >= 5 {
                // Stop retrying automatically after 5 consecutive crashes to protect CPU/battery.
                teardown_firewall();
                self.firewall_active = false;
                return false;
            }
            match self.start_core_and_firewall() {
                Ok(()) => return true,
                Err(err) => {
                    self.last_error = err;
                    self.restart_failures = self.restart_failures.saturating_add(1);
                    let backoff = (15u64 * (1u64 << self.restart_failures.min(4))).min(300);
                    self.next_retry_at = Some(Instant::now() + Duration::from_secs(backoff));
                    return false;
                }
            }
        }
        // Core is alive; cap /tmp/zwrt-cat/core.log so tmpfs usage never grows unbounded.
        trim_log_file_if_oversized(
            Path::new(RUNTIME_LOG),
            MAX_RUNTIME_LOG_BYTES,
            KEEP_RUNTIME_LOG_BYTES,
        );
        // Verify firewall jump rules weren't flushed by OEM network events.
        if !firewall_rules_present(&self.config) {
            if let Err(err) = apply_firewall(&self.config) {
                self.last_error = err;
            } else {
                self.firewall_active = true;
            }
        }
        false
    }

    pub fn status_json(&mut self) -> Value {
        let core = self.core_info();
        let yaml_meta = fs::metadata(self.yaml_path()).ok();
        let yaml_installed = yaml_meta.as_ref().is_some_and(|m| m.is_file() && m.len() > 0);
        let yaml_bytes = yaml_meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let pid = self.running_pid();
        let running = pid.is_some();
        let rss_kb = pid.and_then(pid_rss_kb).unwrap_or(0);
        let uptime_s = if running {
            self.started_at
                .map(|s| now_unix().saturating_sub(s))
                .unwrap_or(0)
        } else {
            0
        };
        let state = if !core.installed {
            "missing_core"
        } else if !yaml_installed {
            "missing_config"
        } else if !self.config.enabled {
            "stopped"
        } else if running {
            "running"
        } else {
            "error"
        };
        let data_files = self.list_data_files();
        let (cache_free_bytes, cache_total_bytes, cache_used_pct) =
            path_storage_stats(&self.data_dir).unwrap_or((0, 0, 0));
        let cache_wipe_protected = crate::u50_sys::is_u50_cache_wipe_protected(&self.data_dir);

        json!({
            "enabled": self.config.enabled,
            "state": state,
            "running": running,
            "pid": pid,
            "rss_kb": rss_kb,
            "uptime_s": uptime_s,
            "firewall_active": running && self.firewall_active,
            "last_error": self.last_error,
            "cache_free_bytes": cache_free_bytes,
            "cache_total_bytes": cache_total_bytes,
            "cache_used_pct": cache_used_pct,
            "cache_wipe_protected": cache_wipe_protected,
            "core": core,
            "yaml": {
                "installed": yaml_installed,
                "bytes": yaml_bytes,
            },
            "data_files": data_files,
            "presets": presets_json(),
            "ports": {
                "mixed": MIXED_PORT,
                "redir": REDIR_PORT,
                "tproxy": TPROXY_PORT,
                "dns": DNS_PORT,
            },
            "isolation": {
                "route_table": ROUTE_TABLE,
                "rule_pref": RULE_PREF_TPROXY,
                "tproxy_fwmark": TPROXY_FWMARK,
                "routing_mark": CORE_ROUTING_MARK,
                "chain_prefix": "ZWRT_CAT_*",
            },
            "config": self.config,
        })
    }
}

fn trim_log_file_if_oversized(path: &Path, max_bytes: u64, keep_bytes: usize) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.len() <= max_bytes {
        return;
    }
    let Ok(data) = fs::read(path) else {
        return;
    };
    let start_raw = data.len().saturating_sub(keep_bytes);
    let start = data[start_raw..]
        .iter()
        .position(|&b| b == b'\n')
        .map(|pos| start_raw + pos + 1)
        .unwrap_or(start_raw);
    let tail = &data[start.min(data.len())..];
    // Rewrite in-place (same inode) so running process's O_APPEND fd seamlessly writes at new EOF.
    if let Ok(mut f) = OpenOptions::new().write(true).truncate(true).open(path) {
        let _ = f.write_all(tail);
    }
}

fn probe_core_version(path: &Path) -> String {
    let out = Command::new(path)
        .arg("-v")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    let Ok(out) = out else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next().unwrap_or("").trim();
    // Extract neutral version token (e.g., v1.19.x) without echoing upstream brand names
    for token in first.split_whitespace() {
        let t = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-');
        if (t.starts_with('v') || t.starts_with('V'))
            && t.len() >= 3
            && t.as_bytes()[1].is_ascii_digit()
        {
            return t.to_owned();
        }
    }
    if first.is_empty() {
        String::new()
    } else {
        "已安装".to_owned()
    }
}

/// Restores persisted proxy-group selections on the local loopback controller.
pub async fn restore_selected_groups(
    base_url: &str,
    secret: &str,
    groups: &BTreeMap<String, String>,
) {
    if groups.is_empty() {
        return;
    }
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()
    else {
        return;
    };
    // Give the core HTTP controller a brief moment to bind 127.0.0.1:19090
    for _ in 0..8 {
        let probe = client
            .get(format!("{base_url}/version"))
            .bearer_auth(secret)
            .send()
            .await;
        if probe.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    for (group, proxy) in groups {
        let encoded = percent_encode_path_segment(group);
        let body = serde_json::to_vec(&json!({ "name": proxy })).unwrap_or_default();
        let _ = client
            .put(format!("{base_url}/proxies/{encoded}"))
            .bearer_auth(secret)
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await;
    }
}

pub fn percent_encode_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Streams an HTTP(S) download directly to a file on disk while reporting progress.
pub async fn download_to_file_with_progress(
    url: &str,
    dest: &Path,
    max_bytes: usize,
    user_agent: Option<&str>,
    progress: Option<&Arc<StdMutex<DownloadState>>>,
) -> Result<u64, String> {
    let valid_url = validate_http_url(url)?;
    if valid_url.is_empty() {
        return Err("下载地址不能为空".to_owned());
    }
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(180))
        .redirect(reqwest::redirect::Policy::limited(8));
    if let Some(ua) = user_agent.map(str::trim).filter(|s| !s.is_empty()) {
        builder = builder.user_agent(ua);
    } else {
        builder = builder.user_agent("zwrt-cat/1.0");
    }
    let client = builder.build().map_err(|e| format!("初始化下载客户端失败: {e}"))?;
    let mut resp = client
        .get(&valid_url)
        .send()
        .await
        .map_err(|e| format!("请求失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("服务器返回 HTTP {}", resp.status().as_u16()));
    }
    let total = resp.content_length().unwrap_or(0);
    if total as usize > max_bytes {
        return Err(format!(
            "文件体积过大（{} MiB），超过上限 {} MiB",
            total / (1024 * 1024),
            max_bytes / (1024 * 1024)
        ));
    }
    if let Some(p) = progress {
        DownloadState::set_stage(p, "downloading");
        DownloadState::set_progress(p, 0, total);
    }
    let mut file = File::create(dest).map_err(|e| format!("创建临时下载文件失败: {e}"))?;
    let mut downloaded: u64 = 0;
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("读取响应失败: {e}"))? {
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if downloaded as usize > max_bytes {
            drop(file);
            let _ = fs::remove_file(dest);
            return Err(format!("下载内容超过 {} MiB 限制", max_bytes / (1024 * 1024)));
        }
        file.write_all(&chunk)
            .map_err(|e| format!("写入下载缓存失败: {e}"))?;
        if let Some(p) = progress {
            DownloadState::set_progress(p, downloaded, total);
        }
    }
    let _ = file.flush();
    Ok(downloaded)
}

/// Downloads bytes from an HTTP(S) URL with bounded size and timeout.
pub async fn download_bounded(
    url: &str,
    max_bytes: usize,
    user_agent: Option<&str>,
) -> Result<Vec<u8>, String> {
    let tmp = PathBuf::from(format!("/tmp/zwrt-cat-dl-{}", random_hex(6)));
    let res = download_to_file_with_progress(url, &tmp, max_bytes, user_agent, None).await;
    match res {
        Ok(_) => {
            let bytes = fs::read(&tmp).map_err(|e| format!("读取下载文件失败: {e}"));
            let _ = fs::remove_file(&tmp);
            bytes
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn data_file_alias(name: &str) -> Option<&'static str> {
    match name {
        "Country.mmdb" => Some("country.mmdb"),
        "country.mmdb" => Some("Country.mmdb"),
        "ASN.mmdb" => Some("GeoLite2-ASN.mmdb"),
        "GeoLite2-ASN.mmdb" => Some("ASN.mmdb"),
        _ => None,
    }
}

#[cfg(unix)]
fn path_storage_stats(path: &Path) -> Option<(u64, u64, u8)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let check_path = if path.exists() {
        path
    } else {
        path.parent().unwrap_or(Path::new("/"))
    };
    let cstr = CString::new(check_path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(cstr.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    let bsize = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    let total = (stat.f_blocks as u64).saturating_mul(bsize);
    let free = (stat.f_bavail as u64).saturating_mul(bsize);
    let used = total.saturating_sub((stat.f_bfree as u64).saturating_mul(bsize));
    let used_pct = if total > 0 {
        ((used.saturating_mul(100)) / total).min(100) as u8
    } else {
        0
    };
    Some((free, total, used_pct))
}

#[cfg(not(unix))]
fn path_storage_stats(_path: &Path) -> Option<(u64, u64, u8)> {
    None
}

fn check_storage_headroom(
    data_dir: &Path,
    dir: &Path,
    incoming_bytes: u64,
    existing_bytes: u64,
) -> Result<(), String> {
    let Some((free, total, _used_pct)) = path_storage_stats(dir) else {
        return Ok(());
    };
    let effective_free = free.saturating_add(existing_bytes);
    let required = incoming_bytes.saturating_add(MIN_CACHE_HEADROOM_BYTES);
    if effective_free < required {
        return Err(format!(
            "存储空间不足：当前可用 {:.1} MB，本次写入并预留 8 MB 安全空间需 {:.1} MB",
            effective_free as f64 / (1024.0 * 1024.0),
            required as f64 / (1024.0 * 1024.0)
        ));
    }
    // Fail-safe: on U50 Pro without the /cache/delta.package wipe guard, never allow
    // writes that could push /cache past 32% (below OEM firmware-ubi-mount.sh's 35% wipe cliff).
    if total > 0 && !crate::u50_sys::is_u50_cache_wipe_protected(data_dir) {
        let projected_free = effective_free.saturating_sub(incoming_bytes);
        let projected_used = total.saturating_sub(projected_free);
        let projected_pct = projected_used.saturating_mul(100) / total;
        if projected_pct > 32 {
            return Err(format!(
                "已拦截写入：当前设备未启用 /cache 防清理保护，写入后分区占用将达 {projected_pct}%（超过 32% 安全上限，重启可能被系统清空 /cache），请先改用精简版规则库或释放空间"
            ));
        }
    }
    Ok(())
}

pub const LITE_PACK_PRESET_IDS: &[&str] = &["country_lite", "geoip_lite", "geosite_lite"];

fn mirror_prefixes(mirror: &str) -> Vec<&'static str> {
    match mirror.trim() {
        "ghproxy" => vec!["https://gh-proxy.com/"],
        "cdn_ghproxy" => vec!["https://cdn.gh-proxy.com/"],
        "hk_ghproxy" => vec!["https://hk.gh-proxy.com/"],
        "direct" => vec![""],
        _ => vec![
            "https://gh-proxy.com/",
            "https://cdn.gh-proxy.com/",
            "https://hk.gh-proxy.com/",
            "",
        ],
    }
}

pub fn presets_json() -> Value {
    json!({
        "mirrors": [
            { "id": "auto", "label": "自动择优（国内加速优先，自动回退）" },
            { "id": "ghproxy", "label": "国内加速源 1 (gh-proxy)" },
            { "id": "cdn_ghproxy", "label": "国内加速源 2 (cdn.gh-proxy)" },
            { "id": "hk_ghproxy", "label": "香港加速源 (hk.gh-proxy)" },
            { "id": "direct", "label": "直连源站" },
        ],
        "cores": [
            {
                "id": "stable_armv7",
                "label": "标准核心 ARMv7（稳定最新 · 推荐）",
                "desc": "自动获取最新稳定版 ARMv7 核心",
                "size_hint": "~20 MB",
            },
            {
                "id": "alpha_armv7",
                "label": "预览核心 ARMv7（测试最新）",
                "desc": "包含最新特性与协议支持，适合尝鲜测试",
                "size_hint": "~22 MB",
            },
        ],
        "data_files": [
            {
                "id": "country_lite",
                "filename": "Country.mmdb",
                "label": "国家 IP 库（精简版 · 推荐）",
                "size_hint": "~400 KB",
                "lite": true,
            },
            {
                "id": "geoip_lite",
                "filename": "geoip.dat",
                "label": "IP 规则库（精简版 · 推荐）",
                "size_hint": "~208 KB",
                "lite": true,
            },
            {
                "id": "geosite_lite",
                "filename": "geosite.dat",
                "label": "域名规则库（精简版 · 推荐）",
                "size_hint": "~172 KB",
                "lite": true,
            },
            {
                "id": "country_full",
                "filename": "Country.mmdb",
                "label": "国家 IP 库（完整版）",
                "size_hint": "~7.5 MB",
                "lite": false,
            },
            {
                "id": "geosite_full",
                "filename": "geosite.dat",
                "label": "域名规则库（完整版）",
                "size_hint": "~4.3 MB",
                "lite": false,
            },
            {
                "id": "geoip_full",
                "filename": "geoip.dat",
                "label": "IP 规则库（完整版）",
                "size_hint": "~16.3 MB",
                "lite": false,
            },
            {
                "id": "asn_full",
                "filename": "ASN.mmdb",
                "label": "ASN 归属库（可选）",
                "size_hint": "~8.9 MB",
                "lite": false,
            },
        ],
    })
}

async fn resolve_core_preset_origin_url(preset_id: &str) -> Result<String, String> {
    // Official open-source ARMv7 release endpoint (kept strictly internal; UI remains brand-neutral)
    let (api_url, fallback_url) = match preset_id {
        "stable_armv7" => (
            "https://api.github.com/repos/MetaCubeX/mihomo/releases/latest",
            "https://github.com/MetaCubeX/mihomo/releases/download/v1.19.35/mihomo-linux-armv7-v1.19.35.gz",
        ),
        "alpha_armv7" => (
            "https://api.github.com/repos/MetaCubeX/mihomo/releases/tags/Prerelease-Alpha",
            "https://github.com/MetaCubeX/mihomo/releases/download/v1.19.35/mihomo-linux-armv7-v1.19.35.gz",
        ),
        _ => return Err("未知的预置核心编号".to_owned()),
    };

    if let Ok(client) = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(4))
        .user_agent("zwrt-cat/1.0")
        .build()
    {
        if let Ok(resp) = client.get(api_url).send().await {
            if resp.status().is_success() {
                if let Ok(raw) = resp.bytes().await {
                    if let Ok(val) = serde_json::from_slice::<Value>(&raw) {
                        if let Some(assets) = val.get("assets").and_then(Value::as_array) {
                            for asset in assets {
                                let name = asset.get("name").and_then(Value::as_str).unwrap_or("");
                                let dl = asset
                                    .get("browser_download_url")
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                if name.contains("linux-armv7-")
                                    && name.ends_with(".gz")
                                    && !name.contains("compatible")
                                    && dl.starts_with("https://")
                                {
                                    return Ok(dl.to_owned());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(fallback_url.to_owned())
}

pub async fn resolve_core_preset_download_url(
    preset_id: &str,
    mirror: &str,
) -> Result<(String, String), String> {
    let origin = resolve_core_preset_origin_url(preset_id).await?;
    let prefix = mirror_prefixes(mirror).into_iter().next().unwrap_or("");
    let url = format!("{prefix}{origin}");
    let filename = origin
        .rsplit('/')
        .next()
        .unwrap_or("core-linux-armv7.gz")
        .to_owned();
    Ok((url, filename))
}

pub fn resolve_data_preset_download_url(preset_id: &str, mirror: &str) -> Result<(String, String), String> {
    let (save_name, remote_name) =
        data_preset_spec(preset_id).ok_or_else(|| "未知的规则数据库预置项".to_owned())?;
    let url = if mirror.trim().is_empty() || mirror.trim() == "auto" {
        format!("https://fastly.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@release/{remote_name}")
    } else {
        let prefix = mirror_prefixes(mirror).into_iter().next().unwrap_or("");
        format!("{prefix}https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/{remote_name}")
    };
    Ok((url, save_name.to_owned()))
}

pub async fn download_core_preset_to_file(
    preset_id: &str,
    mirror: &str,
    dest: &Path,
    progress: Option<&Arc<StdMutex<DownloadState>>>,
) -> Result<u64, String> {
    let origin = resolve_core_preset_origin_url(preset_id).await?;
    let prefixes = mirror_prefixes(mirror);
    let mut last_err = String::from("下载失败");
    for prefix in prefixes {
        let url = format!("{prefix}{origin}");
        match download_to_file_with_progress(&url, dest, MAX_CORE_UPLOAD_BYTES, None, progress)
            .await
        {
            Ok(bytes) => return Ok(bytes),
            Err(e) => last_err = e,
        }
    }
    Err(format!("所有预置下载源均失败：{last_err}"))
}

pub fn data_preset_spec(preset_id: &str) -> Option<(&'static str, &'static str)> {
    // Returns (saved_filename, remote_asset_name)
    match preset_id {
        "country_lite" => Some(("Country.mmdb", "country-lite.mmdb")),
        "geoip_lite" => Some(("geoip.dat", "geoip-lite.dat")),
        "geosite_lite" => Some(("geosite.dat", "geosite-lite.dat")),
        "country_full" => Some(("Country.mmdb", "country.mmdb")),
        "geosite_full" => Some(("geosite.dat", "geosite.dat")),
        "geoip_full" => Some(("geoip.dat", "geoip.dat")),
        "asn_full" => Some(("ASN.mmdb", "GeoLite2-ASN.mmdb")),
        _ => None,
    }
}

pub async fn download_data_preset_with_progress(
    preset_id: &str,
    mirror: &str,
    progress: Option<&Arc<StdMutex<DownloadState>>>,
) -> Result<(String, Vec<u8>), String> {
    let (save_name, remote_name) =
        data_preset_spec(preset_id).ok_or_else(|| "未知的规则数据库预置项".to_owned())?;
    let origin = format!(
        "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/{remote_name}"
    );
    let mut urls: Vec<String> = Vec::new();
    // For auto mode, fastly jsDelivr CDN is fastest & most reliable in mainland China
    if mirror.trim().is_empty() || mirror.trim() == "auto" {
        urls.push(format!(
            "https://fastly.jsdelivr.net/gh/MetaCubeX/meta-rules-dat@release/{remote_name}"
        ));
    }
    for prefix in mirror_prefixes(mirror) {
        urls.push(format!("{prefix}{origin}"));
    }

    let tmp = PathBuf::from(format!("/tmp/zwrt-cat-data-{}", random_hex(6)));
    let mut last_err = String::from("下载失败");
    for url in urls {
        match download_to_file_with_progress(&url, &tmp, MAX_DATA_UPLOAD_BYTES, None, progress)
            .await
        {
            Ok(len) if len > 0 => {
                let bytes = fs::read(&tmp).map_err(|e| format!("读取数据文件失败: {e}"));
                let _ = fs::remove_file(&tmp);
                return bytes.map(|b| (save_name.to_owned(), b));
            }
            Ok(_) => last_err = "返回内容为空".to_owned(),
            Err(e) => last_err = e,
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(format!("下载 {save_name} 失败：{last_err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arm32_elf_validation_accepts_only_arm32_le() {
        let mut elf = vec![0u8; 64];
        elf[0..4].copy_from_slice(b"\x7fELF");
        elf[4] = 1; // 32-bit
        elf[5] = 1; // little endian
        elf[18] = 40; // EM_ARM
        elf[19] = 0;
        assert!(validate_arm32_elf(&elf).is_ok());

        // 64-bit ARM64 should fail
        let mut elf64 = elf.clone();
        elf64[4] = 2;
        elf64[18] = 183;
        assert!(validate_arm32_elf(&elf64).is_err());

        // Non-ELF should fail
        assert!(validate_arm32_elf(b"not an elf binary at all").is_err());
    }

    #[test]
    fn runtime_yaml_forces_safe_ports_disables_tun_and_preserves_dns() {
        let user = "\
port: 7890
external-controller: 0.0.0.0:9090
secret: old
tun:
  enable: true
  stack: system
dns:
  enable: false
  listen: 127.0.0.1:5353
  enhanced-mode: fake-ip
  nameserver:
    - 114.114.114.114
proxies:
  - name: node-a
    type: socks5
    server: 1.2.3.4
    port: 1080
rules:
  - MATCH,DIRECT
";
        let cfg = Config::default();
        let out = build_runtime_yaml(user, &cfg, "s3cr3t");
        assert!(out.contains("redir-port: 7892\n"));
        assert!(out.contains("tproxy-port: 7893\n"));
        assert!(out.contains("routing-mark: 7894\n"));
        assert!(out.contains("external-controller: 127.0.0.1:19090\n"));
        assert!(out.contains("secret: \"s3cr3t\"\n"));
        assert!(out.contains("tun:\n  enable: false\n"));
        assert!(!out.contains("stack: system"));
        assert!(out.contains("listen: 0.0.0.0:1053\n"));
        assert!(out.contains("114.114.114.114"));
        assert!(out.contains("name: node-a"));
        assert!(out.contains("MATCH,DIRECT"));
    }

    #[test]
    fn runtime_yaml_injects_default_dns_when_missing() {
        let user = "proxies:\n  - name: p1\nrules:\n  - MATCH,DIRECT\n";
        let cfg = Config::default();
        let out = build_runtime_yaml(user, &cfg, "abc");
        assert!(out.contains("dns:\n  enable: true\n  listen: 0.0.0.0:1053\n"));
        assert!(out.contains("fake-ip-range: 198.18.0.1/16"));
    }

    #[test]
    fn decode_yaml_supports_plain_and_base64_and_rejects_html() {
        let plain = b"proxies:\n  - name: a\nrules:\n  - MATCH,DIRECT\n";
        assert!(decode_and_validate_yaml(plain).is_ok());

        let b64 = BASE64_STANDARD.encode(plain);
        assert!(decode_and_validate_yaml(b64.as_bytes()).is_ok());

        assert!(decode_and_validate_yaml(b"<html><body>403 Forbidden</body></html>").is_err());
    }

    #[test]
    fn sanitize_clients_dedups_and_normalizes_macs() {
        let out = sanitize_clients(vec![
            ClientRule {
                mac: "AA-BB-CC-DD-EE-FF".into(),
                name: "Phone".into(),
            },
            ClientRule {
                mac: "aa:bb:cc:dd:ee:ff".into(),
                name: "Dup".into(),
            },
        ])
        .unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].mac, "aa:bb:cc:dd:ee:ff");
        assert!(
            sanitize_clients(vec![ClientRule {
                mac: "bad-mac".into(),
                name: String::new(),
            }])
            .is_err()
        );
    }

    #[test]
    fn firewall_isolation_constants_do_not_collide_with_repeater() {
        // Repeater uses table 108, prefs 100/105/108/110/115, fwmark 0x40000
        assert_ne!(ROUTE_TABLE, "108");
        assert!(RULE_PREF_TPROXY.parse::<u32>().unwrap() < 100);
        let out_pref = RULE_PREF_REPEATER_OUTBOUND.parse::<u32>().unwrap();
        assert!(!matches!(out_pref, 100 | 105 | 108 | 110 | 115));
        assert!(out_pref > 105 && out_pref < 115);
        let repeater_mask: u32 = 0x40000;
        let tproxy_mask: u32 = 0x80000;
        assert_eq!(repeater_mask & tproxy_mask, 0);
        assert_eq!(repeater_mask & CORE_ROUTING_MARK, 0);
        assert_eq!(tproxy_mask & CORE_ROUTING_MARK, 0);
    }

    #[test]
    fn cat_dns_order_check_detects_adblock_preemption() {
        let good = "\
-P PREROUTING ACCEPT
-A PREROUTING -j ZWRT_CAT_DNS
-A PREROUTING -j ZWRT_CAT_TCP
-A PREROUTING -i bridge0 -j ZWRT_ADBLOCK_NAT
";
        assert!(nat_prerouting_cat_dns_precedes_adblock(good));

        let bad = "\
-P PREROUTING ACCEPT
-A PREROUTING -i bridge0 -j ZWRT_ADBLOCK_NAT
-A PREROUTING -j ZWRT_CAT_DNS
-A PREROUTING -j ZWRT_CAT_TCP
";
        assert!(!nat_prerouting_cat_dns_precedes_adblock(bad));

        let solo = "-P PREROUTING ACCEPT\n-A PREROUTING -j ZWRT_CAT_DNS\n";
        assert!(nat_prerouting_cat_dns_precedes_adblock(solo));
    }

    #[test]
    fn data_filename_validation_blocks_traversal() {
        assert!(validate_data_filename("Country.mmdb").is_ok());
        assert!(validate_data_filename("geosite.dat").is_ok());
        assert!(validate_data_filename("../etc/passwd").is_err());
        assert!(validate_data_filename(".hidden").is_err());
        assert!(validate_data_filename("a/b.dat").is_err());
    }

    #[test]
    fn file_based_gzip_roundtrip_exceeds_pipe_buffer_without_deadlock() {
        // 512 KiB pseudo-random-ish ARM32 ELF payload > 64 KiB Linux pipe buffer
        let mut elf = vec![0u8; 512 * 1024];
        elf[0..4].copy_from_slice(b"\x7fELF");
        elf[4] = 1;
        elf[5] = 1;
        elf[18] = 40;
        elf[19] = 0;
        for (i, b) in elf.iter_mut().enumerate().skip(64) {
            *b = ((i.wrapping_mul(31) ^ (i >> 5)) & 0xff) as u8;
        }
        let dir = PathBuf::from(format!("/tmp/zwrt-cat-test-{}", random_hex(5)));
        fs::create_dir_all(&dir).unwrap();
        let raw_path = dir.join("in.elf");
        let gz_path = dir.join("out.gz");
        let back_path = dir.join("back.elf");
        fs::write(&raw_path, &elf).unwrap();
        let gz_len = gzip_compress_file(&raw_path, &gz_path).unwrap();
        assert!(gz_len > 0);
        let back_len = gzip_decompress_to_file(&gz_path, &back_path).unwrap();
        assert_eq!(back_len, elf.len() as u64);
        let prepared = prepare_core_from_file(&gz_path).unwrap();
        assert_eq!(prepared.payload_bytes, elf.len() as u64);
        assert!(!prepared.compressed);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn runtime_log_trim_caps_oversized_file_and_preserves_newest_lines() {
        let path = PathBuf::from(format!("/tmp/zwrt-cat-logtest-{}.log", random_hex(5)));
        let mut content = String::new();
        for i in 0..5000 {
            content.push_str(&format!("line-{i:04}: sample runtime log entry\n"));
        }
        fs::write(&path, &content).unwrap();
        assert!(fs::metadata(&path).unwrap().len() > 100_000);
        trim_log_file_if_oversized(&path, 64 * 1024, 8 * 1024);
        let after = fs::read_to_string(&path).unwrap();
        assert!(after.len() <= 8 * 1024);
        assert!(after.contains("line-4999"));
        assert!(!after.contains("line-0000"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn data_file_compresses_large_payload_and_roundtrips() {
        let dir = std::env::temp_dir().join(format!("zwrt-cat-data-test-{}", random_hex(5)));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut store = Store::load(&dir);

        // 256 KiB repetitive payload compresses well below original size
        let payload = vec![b'A'; 256 * 1024];
        store.save_data_file("geosite.dat", &payload).unwrap();

        let files = store.list_data_files();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "geosite.dat");
        assert!(files[0].compressed);
        assert!(files[0].bytes < payload.len() as u64);
        assert!(store.data_files_dir().join("geosite.dat.gz").is_file());
        assert!(!store.data_files_dir().join("geosite.dat").exists());

        store.delete_data_file("geosite.dat").unwrap();
        assert!(store.list_data_files().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
