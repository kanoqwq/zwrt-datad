//! Standardized, future-proof configuration backup (`.datadBackup`), restore,
//! and factory-reset manager.
//!
//! ## Maintainability / Anti-Forget Architecture
//! New features added to `zwrt-datad` store their settings as top-level `*.json`
//! files inside `data_dir` (e.g., `/cache/zwrt-datad/<feature>.json`). Rather
//! than maintaining a fragile allowlist that goes stale whenever a feature is
//! added, this module uses **automatic discovery by default**:
//!
//! 1. **Any top-level `*.json` in `data_dir`** is AUTOMATICALLY classified as
//!    [`ConfigCategory::Settings`] (included in backup, restore, and reset),
//!    UNLESS explicitly placed in:
//!    - [`HARD_EXCLUDED_TOP_LEVEL`] (device private key, runtime/OTA state),
//!    - [`HISTORY_TOP_LEVEL`] (optional usage/activity history), or
//!    - [`CLOUD_TOP_LEVEL`] (optional NMS remote management credentials).
//! 2. Non-JSON config files (such as `cat/config.yaml`, `ui-wallpaper.bin`,
//!    `battery-history.csv`, and U50 Pro DevUI appearance files) are registered
//!    in [`EXTRA_ENTRIES`].
//! 3. Binaries, service units, cryptographic identity (`key.json`), large
//!    downloadable assets (`cat/core*`, `cat/data/*`, `adblock-subs/*`,
//!    DevUI binary/fonts/NES ROMs), and critical EFS backups (`efs-backups/*`)
//!    are **hard-excluded** and can NEVER be exported, overwritten, or deleted.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    path::Path,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

pub const BACKUP_FORMAT: &str = "zwrt-datad-backup";
pub const BACKUP_SCHEMA_VERSION: u32 = 1;
pub const MAX_BACKUP_COMPRESSED_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_BACKUP_DECOMPRESSED_BYTES: usize = 32 * 1024 * 1024;
const MAX_SINGLE_ENTRY_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigCategory {
    Settings,
    Wallpaper,
    Devui,
    History,
    Cloud,
}

impl ConfigCategory {
    pub const ALL: [Self; 5] = [
        Self::Settings,
        Self::Wallpaper,
        Self::Devui,
        Self::History,
        Self::Cloud,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Wallpaper => "wallpaper",
            Self::Devui => "devui",
            Self::History => "history",
            Self::Cloud => "cloud",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Settings => "核心功能配置",
            Self::Wallpaper => "WebUI 自定义壁纸",
            Self::Devui => "屏幕 UI 外观配置",
            Self::History => "历史统计与操作记录",
            Self::Cloud => "NMS 远程管理凭证",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim() {
            "settings" => Some(Self::Settings),
            "wallpaper" => Some(Self::Wallpaper),
            "devui" => Some(Self::Devui),
            "history" => Some(Self::History),
            "cloud" => Some(Self::Cloud),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryScope {
    Data,
    Devui,
}

impl EntryScope {
    fn root<'a>(self, data_dir: &'a Path, devui_dir: Option<&'a Path>) -> Option<&'a Path> {
        match self {
            Self::Data => Some(data_dir),
            Self::Devui => devui_dir,
        }
    }
}

/// Top-level JSON files inside `data_dir` that are NEVER part of backup or reset.
const HARD_EXCLUDED_TOP_LEVEL: &[&str] = &[
    "key.json",
    "ota-state.json",
    "cloud-update.json",
    "diag-status.json",
    "diag-stream-status.json",
];

/// Top-level JSON files classified as optional history (not core settings).
const HISTORY_TOP_LEVEL: &[&str] = &[
    "traffic-history.json",
    "activity.json",
];

/// Top-level JSON files classified as sensitive cloud/NMS credentials.
const CLOUD_TOP_LEVEL: &[&str] = &[
    "cloud.json",
];

/// Pretty Chinese labels for known config files. Any newly added top-level
/// `*.json` not listed here is still auto-discovered under `Settings`!
const KNOWN_LABELS: &[(&str, &str)] = &[
    ("wifi-repeater.json", "Wi-Fi 中继配置"),
    ("cat-keeper.json", "养猫策略与分流配置"),
    ("cat/config.yaml", "养猫 YAML 规则配置"),
    ("adblock-config.json", "DNS 广告过滤配置"),
    ("static-leases.json", "静态 DHCP 租约"),
    ("ttl-config.json", "蜂窝 TTL 与网络性能"),
    ("cpu-tune.json", "CPU 与温控配置"),
    ("charge-limit.json", "电池充电保护"),
    ("u50-powerbank.json", "USB-A 供电管理"),
    ("ui-theme.json", "界面主题与外观"),
    ("ui-wallpaper.bin", "WebUI 背景壁纸"),
    ("sms-forward.json", "短信转发配置"),
    ("scheduled-tasks.json", "定时任务"),
    ("reboot-schedule.json", "定时重启"),
    ("network-recovery.json", "断网自动恢复"),
    ("traffic-limit.json", "流量限额配置"),
    ("ota.json", "更新设置"),
    ("neighbor.json", "邻区监测配置"),
    ("traffic-history.json", "历史流量统计"),
    ("battery-history.csv", "电池历史曲线"),
    ("activity.json", "通知与执行记录"),
    ("cloud.json", "NMS 远程管理配置"),
    ("wallpaper.cfg", "屏幕 UI 外观参数"),
    ("autostart", "屏幕 UI 开机自启"),
    ("wallpaper.png", "屏幕 UI 背景壁纸 (PNG)"),
    ("wallpaper.jpg", "屏幕 UI 背景壁纸 (JPG)"),
];

struct ExtraEntrySpec {
    scope: EntryScope,
    rel_path: &'static str,
    category: ConfigCategory,
    binary: bool,
    default_mode: u32,
}

/// Explicitly registered non-top-level-JSON config files.
const EXTRA_ENTRIES: &[ExtraEntrySpec] = &[
    ExtraEntrySpec {
        scope: EntryScope::Data,
        rel_path: "cat/config.yaml",
        category: ConfigCategory::Settings,
        binary: false,
        default_mode: 0o600,
    },
    ExtraEntrySpec {
        scope: EntryScope::Data,
        rel_path: "ui-wallpaper.bin",
        category: ConfigCategory::Wallpaper,
        binary: true,
        default_mode: 0o644,
    },
    ExtraEntrySpec {
        scope: EntryScope::Data,
        rel_path: "battery-history.csv",
        category: ConfigCategory::History,
        binary: false,
        default_mode: 0o600,
    },
    ExtraEntrySpec {
        scope: EntryScope::Devui,
        rel_path: "wallpaper.cfg",
        category: ConfigCategory::Devui,
        binary: false,
        default_mode: 0o644,
    },
    ExtraEntrySpec {
        scope: EntryScope::Devui,
        rel_path: "autostart",
        category: ConfigCategory::Devui,
        binary: false,
        default_mode: 0o644,
    },
    ExtraEntrySpec {
        scope: EntryScope::Devui,
        rel_path: "wallpaper.png",
        category: ConfigCategory::Devui,
        binary: true,
        default_mode: 0o644,
    },
    ExtraEntrySpec {
        scope: EntryScope::Devui,
        rel_path: "wallpaper.jpg",
        category: ConfigCategory::Devui,
        binary: true,
        default_mode: 0o644,
    },
];

#[derive(Clone, Debug)]
struct ClassifiedEntry {
    scope: EntryScope,
    rel_path: String,
    category: ConfigCategory,
    label: String,
    binary: bool,
    default_mode: u32,
    auto_discovered: bool,
}

fn known_label(rel_path: &str) -> Option<&'static str> {
    KNOWN_LABELS
        .iter()
        .find(|(p, _)| *p == rel_path)
        .map(|(_, label)| *label)
}

fn is_safe_top_level_json(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 96
        || name.starts_with('.')
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || !name.ends_with(".json")
        || name.ends_with(".tmp.json")
    {
        return false;
    }
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Authoritative policy classifier used for BOTH export discovery AND import/reset
/// validation. Any path returning `None` is strictly forbidden from backup,
/// restore, or reset.
fn classify_path(scope: EntryScope, rel_path: &str) -> Option<ClassifiedEntry> {
    if rel_path.is_empty()
        || rel_path.starts_with('/')
        || rel_path.starts_with('.')
        || rel_path.contains('\\')
        || rel_path.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return None;
    }
    if let Some(spec) = EXTRA_ENTRIES
        .iter()
        .find(|e| e.scope == scope && e.rel_path == rel_path)
    {
        return Some(ClassifiedEntry {
            scope,
            rel_path: spec.rel_path.to_owned(),
            category: spec.category,
            label: known_label(spec.rel_path)
                .unwrap_or(spec.rel_path)
                .to_owned(),
            binary: spec.binary,
            default_mode: spec.default_mode,
            auto_discovered: false,
        });
    }
    if scope == EntryScope::Data && is_safe_top_level_json(rel_path) {
        if HARD_EXCLUDED_TOP_LEVEL.contains(&rel_path) {
            return None;
        }
        let category = if HISTORY_TOP_LEVEL.contains(&rel_path) {
            ConfigCategory::History
        } else if CLOUD_TOP_LEVEL.contains(&rel_path) {
            ConfigCategory::Cloud
        } else {
            ConfigCategory::Settings
        };
        let (label, auto_discovered) = match known_label(rel_path) {
            Some(l) => (l.to_owned(), false),
            None => (format!("扩展配置 ({rel_path})"), true),
        };
        return Some(ClassifiedEntry {
            scope,
            rel_path: rel_path.to_owned(),
            category,
            label,
            binary: false,
            default_mode: 0o600,
            auto_discovered,
        });
    }
    None
}

#[derive(Clone, Debug, Serialize)]
pub struct DiscoveredFile {
    pub scope: EntryScope,
    pub path: String,
    pub category: ConfigCategory,
    pub label: String,
    pub bytes: u64,
    pub auto_discovered: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BackupSelection {
    #[serde(default = "default_true")]
    pub include_settings: bool,
    #[serde(default = "default_true")]
    pub include_wallpaper: bool,
    #[serde(default = "default_true")]
    pub include_devui: bool,
    #[serde(default)]
    pub include_history: bool,
    #[serde(default)]
    pub include_cloud: bool,
}

fn default_true() -> bool {
    true
}

impl Default for BackupSelection {
    fn default() -> Self {
        Self {
            include_settings: true,
            include_wallpaper: true,
            include_devui: true,
            include_history: false,
            include_cloud: false,
        }
    }
}

impl BackupSelection {
    pub fn categories(&self) -> BTreeSet<ConfigCategory> {
        let mut set = BTreeSet::new();
        if self.include_settings {
            set.insert(ConfigCategory::Settings);
        }
        if self.include_wallpaper {
            set.insert(ConfigCategory::Wallpaper);
        }
        if self.include_devui {
            set.insert(ConfigCategory::Devui);
        }
        if self.include_history {
            set.insert(ConfigCategory::History);
        }
        if self.include_cloud {
            set.insert(ConfigCategory::Cloud);
        }
        set
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct BackupEntryPayload {
    scope: EntryScope,
    path: String,
    category: ConfigCategory,
    #[serde(default)]
    mode: u32,
    sha256: String,
    encoding: String,
    content: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct BackupArchive {
    format: String,
    schema_version: u32,
    created_at: u64,
    app_version: String,
    model: String,
    entries: Vec<BackupEntryPayload>,
    bundle_sha256: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct InspectedBackup {
    pub format: String,
    pub schema_version: u32,
    pub created_at: u64,
    pub app_version: String,
    pub model: String,
    pub compressed_bytes: usize,
    pub entry_count: usize,
    pub total_raw_bytes: u64,
    pub categories: Vec<Value>,
    pub entries: Vec<Value>,
}

struct VerifiedEntry {
    classified: ClassifiedEntry,
    mode: u32,
    bytes: Vec<u8>,
}

struct VerifiedBackup {
    archive: BackupArchive,
    entries: Vec<VerifiedEntry>,
    compressed_bytes: usize,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn compute_bundle_sha256(entries: &[BackupEntryPayload]) -> String {
    let mut hasher = Sha256::new();
    for e in entries {
        let scope_s = match e.scope {
            EntryScope::Data => "data",
            EntryScope::Devui => "devui",
        };
        hasher.update(scope_s.as_bytes());
        hasher.update(b":");
        hasher.update(e.path.as_bytes());
        hasher.update(b":");
        hasher.update(e.sha256.as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn gzip_compress_bytes(raw: &[u8]) -> Result<Vec<u8>, String> {
    let tmp_dir = std::env::temp_dir();
    let tag = random_hex(6);
    let in_path = tmp_dir.join(format!("zwrt-backup-in-{tag}.json"));
    let out_path = tmp_dir.join(format!("zwrt-backup-out-{tag}.gz"));
    fs::write(&in_path, raw).map_err(|e| format!("写入临时备份文件失败: {e}"))?;
    let out_file = File::create(&out_path).map_err(|e| {
        let _ = fs::remove_file(&in_path);
        format!("创建压缩输出文件失败: {e}")
    })?;
    let status = Command::new("gzip")
        .args(["-c"])
        .arg(&in_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::null())
        .status();
    let _ = fs::remove_file(&in_path);
    let res = match status {
        Ok(s) if s.success() => fs::read(&out_path).map_err(|e| format!("读取压缩备份失败: {e}")),
        Ok(_) => Err("gzip 压缩配置备份失败".to_owned()),
        Err(e) => Err(format!("调用 gzip 压缩失败: {e}")),
    };
    let _ = fs::remove_file(&out_path);
    let gz = res?;
    if gz.len() < 10 || !gz.starts_with(&[0x1f, 0x8b]) {
        return Err("生成的备份压缩文件异常".to_owned());
    }
    Ok(gz)
}

fn gzip_decompress_bytes(gz: &[u8]) -> Result<Vec<u8>, String> {
    if gz.is_empty() {
        return Err("备份文件为空".to_owned());
    }
    if gz.len() > MAX_BACKUP_COMPRESSED_BYTES {
        return Err(format!(
            "备份文件超过 {} MB 限制",
            MAX_BACKUP_COMPRESSED_BYTES / (1024 * 1024)
        ));
    }
    if gz.len() < 10 || !gz.starts_with(&[0x1f, 0x8b]) {
        return Err("无效的 .datadBackup 文件（非 gzip 压缩格式）".to_owned());
    }
    let tmp_dir = std::env::temp_dir();
    let tag = random_hex(6);
    let in_path = tmp_dir.join(format!("zwrt-restore-in-{tag}.gz"));
    let out_path = tmp_dir.join(format!("zwrt-restore-out-{tag}.json"));
    fs::write(&in_path, gz).map_err(|e| format!("写入临时解压文件失败: {e}"))?;
    let out_file = File::create(&out_path).map_err(|e| {
        let _ = fs::remove_file(&in_path);
        format!("创建解压目标失败: {e}")
    })?;
    let status = Command::new("gzip")
        .args(["-dc"])
        .arg(&in_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::null())
        .status();
    let _ = fs::remove_file(&in_path);
    let res = match status {
        Ok(s) if s.success() => {
            let len = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
            if len == 0 {
                Err("备份文件解压后为空".to_owned())
            } else if len > MAX_BACKUP_DECOMPRESSED_BYTES as u64 {
                Err(format!(
                    "备份解压体积超过 {} MB 安全上限",
                    MAX_BACKUP_DECOMPRESSED_BYTES / (1024 * 1024)
                ))
            } else {
                fs::read(&out_path).map_err(|e| format!("读取解压备份失败: {e}"))
            }
        }
        Ok(_) => Err("备份文件损坏或无法解压（gzip 校验失败）".to_owned()),
        Err(e) => Err(format!("调用 gzip 解压失败: {e}")),
    };
    let _ = fs::remove_file(&out_path);
    res
}

fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
    }
    let tmp = path.with_extension(format!("bak-tmp-{}", random_hex(4)));
    fs::write(&tmp, bytes).map_err(|e| format!("写入临时文件失败: {e}"))?;
    #[cfg(unix)]
    {
        let sanitized = if mode == 0 { 0o600 } else { mode & 0o666 };
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(sanitized));
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("替换目标文件失败: {e}")
    })
}

/// Discover every existing managed config file across `data_dir` and optional `devui_dir`.
pub fn discover_files(data_dir: &Path, devui_dir: Option<&Path>) -> Vec<DiscoveredFile> {
    let mut seen: BTreeSet<(EntryScope, String)> = BTreeSet::new();
    let mut out = Vec::new();

    // 1. Auto-discover ALL top-level `*.json` files in `data_dir`.
    if let Ok(rd) = fs::read_dir(data_dir) {
        for entry in rd.flatten() {
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if let Some(c) = classify_path(EntryScope::Data, &name) {
                if seen.insert((c.scope, c.rel_path.clone())) {
                    out.push(DiscoveredFile {
                        scope: c.scope,
                        path: c.rel_path,
                        category: c.category,
                        label: c.label,
                        bytes: meta.len(),
                        auto_discovered: c.auto_discovered,
                    });
                }
            }
        }
    }

    // 2. Check all explicitly registered non-top-level-JSON config files.
    for spec in EXTRA_ENTRIES {
        let Some(root) = spec.scope.root(data_dir, devui_dir) else {
            continue;
        };
        let full = root.join(spec.rel_path);
        let Ok(meta) = fs::symlink_metadata(&full) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        if let Some(c) = classify_path(spec.scope, spec.rel_path) {
            if seen.insert((c.scope, c.rel_path.clone())) {
                out.push(DiscoveredFile {
                    scope: c.scope,
                    path: c.rel_path,
                    category: c.category,
                    label: c.label,
                    bytes: meta.len(),
                    auto_discovered: c.auto_discovered,
                });
            }
        }
    }

    out.sort_by(|a, b| a.category.cmp(&b.category).then_with(|| a.path.cmp(&b.path)));
    out
}

pub fn status_json(data_dir: &Path, devui_dir: Option<&Path>) -> Value {
    let files = discover_files(data_dir, devui_dir);
    let mut by_cat: BTreeMap<ConfigCategory, Vec<&DiscoveredFile>> = BTreeMap::new();
    for f in &files {
        by_cat.entry(f.category).or_default().push(f);
    }
    let categories: Vec<Value> = ConfigCategory::ALL
        .iter()
        .map(|cat| {
            let list = by_cat.get(cat).map(Vec::as_slice).unwrap_or(&[]);
            let total_bytes: u64 = list.iter().map(|f| f.bytes).sum();
            let items: Vec<Value> = list
                .iter()
                .map(|f| {
                    json!({
                        "scope": f.scope,
                        "path": f.path,
                        "label": f.label,
                        "bytes": f.bytes,
                        "auto_discovered": f.auto_discovered,
                    })
                })
                .collect();
            json!({
                "id": cat.id(),
                "label": cat.label(),
                "count": list.len(),
                "bytes": total_bytes,
                "items": items,
            })
        })
        .collect();
    let (free_bytes, total_bytes, used_pct) =
        crate::u50_sys::path_storage_stats(data_dir).unwrap_or((0, 0, 0));
    json!({
        "format": BACKUP_FORMAT,
        "schema_version": BACKUP_SCHEMA_VERSION,
        "extension": ".datadBackup",
        "file_count": files.len(),
        "total_bytes": files.iter().map(|f| f.bytes).sum::<u64>(),
        "categories": categories,
        "storage": {
            "free_bytes": free_bytes,
            "total_bytes": total_bytes,
            "used_pct": used_pct,
            "headroom_bytes": crate::u50_sys::MIN_CACHE_HEADROOM_BYTES,
        },
        "excluded_note": "自动保护程序本体、屏幕 UI 本体、养猫核心与规则库、EFS 备份、NES 游戏及设备密钥，不会被备份覆盖或重置删除。",
    })
}

pub fn export_backup(
    data_dir: &Path,
    devui_dir: Option<&Path>,
    selection: &BackupSelection,
    app_version: &str,
    model: &str,
) -> Result<(Vec<u8>, usize), String> {
    let wanted = selection.categories();
    if wanted.is_empty() {
        return Err("请至少选择一项要导出的配置分类".to_owned());
    }
    let discovered = discover_files(data_dir, devui_dir);
    let mut entries = Vec::new();

    for file in discovered {
        if !wanted.contains(&file.category) {
            continue;
        }
        let Some(root) = file.scope.root(data_dir, devui_dir) else {
            continue;
        };
        let full = root.join(&file.path);
        let bytes = fs::read(&full).map_err(|e| format!("读取 {} 失败: {e}", file.path))?;
        if bytes.len() > MAX_SINGLE_ENTRY_BYTES {
            continue;
        }
        let Some(c) = classify_path(file.scope, &file.path) else {
            continue;
        };
        let mode = {
            #[cfg(unix)]
            {
                fs::metadata(&full)
                    .map(|m| m.permissions().mode() & 0o666)
                    .unwrap_or(c.default_mode)
            }
            #[cfg(not(unix))]
            {
                c.default_mode
            }
        };
        let (encoding, content) = if c.binary {
            ("base64".to_owned(), BASE64.encode(&bytes))
        } else {
            match String::from_utf8(bytes.clone()) {
                Ok(s) => ("utf8".to_owned(), s),
                Err(_) => ("base64".to_owned(), BASE64.encode(&bytes)),
            }
        };
        entries.push(BackupEntryPayload {
            scope: c.scope,
            path: c.rel_path,
            category: c.category,
            mode,
            sha256: sha256_hex(&bytes),
            encoding,
            content,
        });
    }

    if entries.is_empty() {
        return Err("所选分类当前没有可导出的配置文件".to_owned());
    }

    let bundle_sha256 = compute_bundle_sha256(&entries);
    let count = entries.len();
    let archive = BackupArchive {
        format: BACKUP_FORMAT.to_owned(),
        schema_version: BACKUP_SCHEMA_VERSION,
        created_at: now_unix(),
        app_version: app_version.to_owned(),
        model: model.to_owned(),
        entries,
        bundle_sha256,
    };
    let raw_json = serde_json::to_vec(&archive).map_err(|e| format!("序列化备份失败: {e}"))?;
    let gz = gzip_compress_bytes(&raw_json)?;
    Ok((gz, count))
}

fn parse_and_verify_backup(gz: &[u8]) -> Result<VerifiedBackup, String> {
    let raw = gzip_decompress_bytes(gz)?;
    let archive: BackupArchive =
        serde_json::from_slice(&raw).map_err(|e| format!("备份内容解析失败: {e}"))?;
    if archive.format != BACKUP_FORMAT {
        return Err("不是有效的 zwrt-datad 配置备份文件".to_owned());
    }
    if archive.schema_version == 0 || archive.schema_version > BACKUP_SCHEMA_VERSION {
        return Err(format!(
            "不支持的备份格式版本 v{}（当前支持 v{}）",
            archive.schema_version, BACKUP_SCHEMA_VERSION
        ));
    }
    if archive.entries.len() > MAX_ENTRIES {
        return Err("备份包含的文件数量超过安全上限".to_owned());
    }
    let expected_bundle = compute_bundle_sha256(&archive.entries);
    if archive.bundle_sha256 != expected_bundle {
        return Err("备份文件整包 SHA-256 校验失败，文件可能已损坏或被篡改".to_owned());
    }

    let mut seen: BTreeSet<(EntryScope, String)> = BTreeSet::new();
    let mut verified = Vec::with_capacity(archive.entries.len());
    for entry in &archive.entries {
        let classified = classify_path(entry.scope, &entry.path).ok_or_else(|| {
            format!("备份包含不允许导入的路径：{}", entry.path)
        })?;
        if !seen.insert((classified.scope, classified.rel_path.clone())) {
            return Err(format!("备份包含重复项：{}", entry.path));
        }
        let bytes = match entry.encoding.as_str() {
            "utf8" => entry.content.as_bytes().to_vec(),
            "base64" => BASE64
                .decode(entry.content.as_bytes())
                .map_err(|_| format!("条目 {} 的 Base64 数据损坏", entry.path))?,
            other => return Err(format!("不支持的条目编码：{other}")),
        };
        if bytes.len() > MAX_SINGLE_ENTRY_BYTES {
            return Err(format!("条目 {} 体积超过安全限制", entry.path));
        }
        if sha256_hex(&bytes) != entry.sha256 {
            return Err(format!("条目 {} 的 SHA-256 校验失败", entry.path));
        }
        // Extra sanity check for JSON entries: ensure valid JSON so broken files never get written.
        if classified.rel_path.ends_with(".json")
            && serde_json::from_slice::<Value>(&bytes).is_err()
        {
            return Err(format!("条目 {} 不是合法的 JSON 配置", entry.path));
        }
        verified.push(VerifiedEntry {
            mode: if entry.mode == 0 {
                classified.default_mode
            } else {
                entry.mode & 0o666
            },
            classified,
            bytes,
        });
    }

    Ok(VerifiedBackup {
        archive,
        entries: verified,
        compressed_bytes: gz.len(),
    })
}

pub fn inspect_backup(gz: &[u8]) -> Result<InspectedBackup, String> {
    let parsed = parse_and_verify_backup(gz)?;
    let mut by_cat: BTreeMap<ConfigCategory, (usize, u64)> = BTreeMap::new();
    let mut total_raw = 0u64;
    let mut entry_views = Vec::with_capacity(parsed.entries.len());

    for e in &parsed.entries {
        let len = e.bytes.len() as u64;
        total_raw = total_raw.saturating_add(len);
        let slot = by_cat.entry(e.classified.category).or_insert((0, 0));
        slot.0 += 1;
        slot.1 = slot.1.saturating_add(len);
        entry_views.push(json!({
            "scope": e.classified.scope,
            "path": e.classified.rel_path,
            "category": e.classified.category.id(),
            "label": e.classified.label,
            "bytes": len,
            "auto_discovered": e.classified.auto_discovered,
        }));
    }

    let categories: Vec<Value> = ConfigCategory::ALL
        .iter()
        .filter_map(|cat| {
            let (count, bytes) = by_cat.get(cat).copied()?;
            Some(json!({
                "id": cat.id(),
                "label": cat.label(),
                "count": count,
                "bytes": bytes,
            }))
        })
        .collect();

    Ok(InspectedBackup {
        format: parsed.archive.format,
        schema_version: parsed.archive.schema_version,
        created_at: parsed.archive.created_at,
        app_version: parsed.archive.app_version,
        model: parsed.archive.model,
        compressed_bytes: parsed.compressed_bytes,
        entry_count: parsed.entries.len(),
        total_raw_bytes: total_raw,
        categories,
        entries: entry_views,
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct RestoreSummary {
    pub restored_count: usize,
    pub removed_count: usize,
    pub restored_paths: Vec<String>,
    pub removed_paths: Vec<String>,
    pub touched_devui: bool,
}

/// Run ALL non-destructive restore checks (gzip/JSON/SHA-256 integrity,
/// non-empty category match, symlink safety, and 8 MiB storage headroom)
/// BEFORE stopping live network/proxy engines.
pub fn preflight_restore(
    data_dir: &Path,
    devui_dir: Option<&Path>,
    gz: &[u8],
    allowed_categories: Option<&BTreeSet<ConfigCategory>>,
) -> Result<usize, String> {
    let parsed = parse_and_verify_backup(gz)?;
    let selected: Vec<&VerifiedEntry> = parsed
        .entries
        .iter()
        .filter(|e| {
            allowed_categories
                .map(|set| set.contains(&e.classified.category))
                .unwrap_or(true)
        })
        .collect();
    if selected.is_empty() {
        return Err("所选分类在备份文件中没有可恢复的配置项".to_owned());
    }
    let mut incoming_total = 0u64;
    let mut existing_total = 0u64;
    for e in &selected {
        let Some(root) = e.classified.scope.root(data_dir, devui_dir) else {
            continue;
        };
        if e.classified.scope == EntryScope::Devui && !root.is_dir() {
            continue;
        }
        let target = root.join(&e.classified.rel_path);
        if fs::symlink_metadata(&target)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(format!("拒绝写入符号链接目标：{}", e.classified.rel_path));
        }
        incoming_total = incoming_total.saturating_add(e.bytes.len() as u64);
        existing_total = existing_total.saturating_add(
            fs::metadata(&target).map(|m| m.len()).unwrap_or(0),
        );
    }
    crate::u50_sys::check_storage_headroom(data_dir, incoming_total, existing_total)?;
    Ok(selected.len())
}

pub fn apply_restore(
    data_dir: &Path,
    devui_dir: Option<&Path>,
    gz: &[u8],
    allowed_categories: Option<&BTreeSet<ConfigCategory>>,
    replace_existing: bool,
) -> Result<RestoreSummary, String> {
    let parsed = parse_and_verify_backup(gz)?;
    let selected: Vec<&VerifiedEntry> = parsed
        .entries
        .iter()
        .filter(|e| {
            allowed_categories
                .map(|set| set.contains(&e.classified.category))
                .unwrap_or(true)
        })
        .collect();

    if selected.is_empty() {
        return Err("所选分类在备份文件中没有可恢复的配置项".to_owned());
    }

    // Check 8 MiB storage headroom BEFORE touching any file on disk.
    let mut incoming_total = 0u64;
    let mut existing_total = 0u64;
    for e in &selected {
        let Some(root) = e.classified.scope.root(data_dir, devui_dir) else {
            continue;
        };
        incoming_total = incoming_total.saturating_add(e.bytes.len() as u64);
        existing_total = existing_total.saturating_add(
            fs::metadata(root.join(&e.classified.rel_path))
                .map(|m| m.len())
                .unwrap_or(0),
        );
    }
    crate::u50_sys::check_storage_headroom(data_dir, incoming_total, existing_total)?;

    let restored_keys: BTreeSet<(EntryScope, String)> = selected
        .iter()
        .map(|e| (e.classified.scope, e.classified.rel_path.clone()))
        .collect();
    let restored_cats: BTreeSet<ConfigCategory> =
        selected.iter().map(|e| e.classified.category).collect();

    let mut restored_paths = Vec::new();
    let mut removed_paths = Vec::new();
    let mut touched_devui = false;

    for e in &selected {
        let Some(root) = e.classified.scope.root(data_dir, devui_dir) else {
            continue;
        };
        if e.classified.scope == EntryScope::Devui && !root.is_dir() {
            continue;
        }
        let target = root.join(&e.classified.rel_path);
        // Prevent restoring into a symlink
        if fs::symlink_metadata(&target)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(format!("拒绝写入符号链接目标：{}", e.classified.rel_path));
        }
        atomic_write(&target, &e.bytes, e.mode)?;
        if e.classified.scope == EntryScope::Devui {
            touched_devui = true;
            // If restoring one wallpaper format (png/jpg), clear the opposite format
            if e.classified.rel_path == "wallpaper.png" {
                let _ = fs::remove_file(root.join("wallpaper.jpg"));
            } else if e.classified.rel_path == "wallpaper.jpg" {
                let _ = fs::remove_file(root.join("wallpaper.png"));
            }
        }
        restored_paths.push(e.classified.rel_path.clone());
    }

    // Remove stale files belonging to the restored categories when replace_existing=true.
    if replace_existing {
        let existing_files = discover_files(data_dir, devui_dir);
        for f in existing_files {
            if restored_cats.contains(&f.category)
                && !restored_keys.contains(&(f.scope, f.path.clone()))
            {
                if let Some(root) = f.scope.root(data_dir, devui_dir) {
                    if fs::remove_file(root.join(&f.path)).is_ok() {
                        if f.scope == EntryScope::Devui {
                            touched_devui = true;
                        }
                        removed_paths.push(f.path);
                    }
                }
            }
        }
    }

    let _ = crate::u50_sys::ensure_u50_cache_wipe_guard(data_dir);
    Ok(RestoreSummary {
        restored_count: restored_paths.len(),
        removed_count: removed_paths.len(),
        restored_paths,
        removed_paths,
        touched_devui,
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct ResetSummary {
    pub removed_count: usize,
    pub removed_paths: Vec<String>,
    pub touched_devui: bool,
}

pub fn apply_reset(
    data_dir: &Path,
    devui_dir: Option<&Path>,
    categories: &BTreeSet<ConfigCategory>,
) -> Result<ResetSummary, String> {
    if categories.is_empty() {
        return Err("请至少选择一项要重置的分类".to_owned());
    }
    let existing = discover_files(data_dir, devui_dir);
    let mut removed_paths = Vec::new();
    let mut touched_devui = false;

    for f in existing {
        if !categories.contains(&f.category) {
            continue;
        }
        let Some(root) = f.scope.root(data_dir, devui_dir) else {
            continue;
        };
        if fs::remove_file(root.join(&f.path)).is_ok() {
            if f.scope == EntryScope::Devui {
                touched_devui = true;
            }
            removed_paths.push(f.path);
        }
    }

    // When resetting core settings, also clear re-downloadable adblock subscription caches
    // (never touching cat/core*, cat/data/*, efs-backups/*, or key.json).
    if categories.contains(&ConfigCategory::Settings) {
        let subs_dir = data_dir.join("adblock-subs");
        if subs_dir.is_dir() {
            if let Ok(rd) = fs::read_dir(&subs_dir) {
                for entry in rd.flatten() {
                    if fs::symlink_metadata(entry.path())
                        .map(|m| m.file_type().is_file())
                        .unwrap_or(false)
                    {
                        let _ = fs::remove_file(entry.path());
                    }
                }
            }
        }
    }

    let _ = crate::u50_sys::ensure_u50_cache_wipe_guard(data_dir);
    Ok(ResetSummary {
        removed_count: removed_paths.len(),
        removed_paths,
        touched_devui,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_discovers_future_json_and_hard_excludes_sensitive_or_binary_files() {
        let base = std::env::temp_dir().join(format!("zwrt-backup-disc-{}", random_hex(5)));
        let _ = fs::remove_dir_all(&base);
        let data = base.join("data");
        let devui = base.join("devui");
        fs::create_dir_all(data.join("cat/data")).unwrap();
        fs::create_dir_all(data.join("efs-backups")).unwrap();
        fs::create_dir_all(&devui).unwrap();

        // Future feature JSON added later without touching config_backup.rs:
        fs::write(data.join("future-feature.json"), br#"{"enabled":true}"#).unwrap();
        // Known settings & non-JSON configs:
        fs::write(data.join("wifi-repeater.json"), br#"{"ssid":"Lab"}"#).unwrap();
        fs::write(data.join("cat/config.yaml"), b"proxies: []\n").unwrap();
        fs::write(data.join("ui-wallpaper.bin"), b"\x89PNG\r\n\x1a\nfake").unwrap();
        fs::write(data.join("traffic-history.json"), br#"{"days":{}}"#).unwrap();
        fs::write(data.join("cloud.json"), br#"{"token":"secret"}"#).unwrap();
        fs::write(devui.join("wallpaper.cfg"), b"dim=30\n").unwrap();

        // Hard-excluded files that MUST NEVER be exported or deleted:
        fs::write(data.join("key.json"), br#"{"private":"never"}"#).unwrap();
        fs::write(data.join("ota-state.json"), br#"{"state":"ok"}"#).unwrap();
        fs::write(data.join("zwrt-datad"), b"ELF-binary").unwrap();
        fs::write(data.join("cat/core.gz"), b"core-blob").unwrap();
        fs::write(data.join("cat/data/geoip.dat.gz"), b"geoip").unwrap();
        fs::write(data.join("efs-backups/nv.bin"), b"efs").unwrap();
        fs::write(devui.join("zwrt-devui-u50pro"), b"devui-bin").unwrap();

        let files = discover_files(&data, Some(&devui));
        let names: Vec<(&str, ConfigCategory, bool)> = files
            .iter()
            .map(|f| (f.path.as_str(), f.category, f.auto_discovered))
            .collect();

        assert!(names.contains(&("future-feature.json", ConfigCategory::Settings, true)));
        assert!(names.contains(&("wifi-repeater.json", ConfigCategory::Settings, false)));
        assert!(names.contains(&("cat/config.yaml", ConfigCategory::Settings, false)));
        assert!(names.contains(&("ui-wallpaper.bin", ConfigCategory::Wallpaper, false)));
        assert!(names.contains(&("traffic-history.json", ConfigCategory::History, false)));
        assert!(names.contains(&("cloud.json", ConfigCategory::Cloud, false)));
        assert!(names.contains(&("wallpaper.cfg", ConfigCategory::Devui, false)));

        for forbidden in [
            "key.json",
            "ota-state.json",
            "zwrt-datad",
            "cat/core.gz",
            "cat/data/geoip.dat.gz",
            "efs-backups/nv.bin",
            "zwrt-devui-u50pro",
        ] {
            assert!(
                !files.iter().any(|f| f.path == forbidden),
                "forbidden path leaked: {forbidden}"
            );
        }

        // Security classifier rejects traversal and forbidden paths
        assert!(classify_path(EntryScope::Data, "../etc/passwd").is_none());
        assert!(classify_path(EntryScope::Data, "key.json").is_none());
        assert!(classify_path(EntryScope::Data, "zwrt-datad").is_none());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn gzip_backup_roundtrip_inspect_restore_and_reset() {
        let base = std::env::temp_dir().join(format!("zwrt-backup-rt-{}", random_hex(5)));
        let _ = fs::remove_dir_all(&base);
        let data = base.join("data");
        let devui = base.join("devui");
        fs::create_dir_all(data.join("cat")).unwrap();
        fs::create_dir_all(&devui).unwrap();

        fs::write(data.join("wifi-repeater.json"), br#"{"ssid":"Home5G"}"#).unwrap();
        fs::write(data.join("future-plugin.json"), br#"{"k":42}"#).unwrap();
        fs::write(data.join("cat/config.yaml"), b"mode: rule\n").unwrap();
        fs::write(data.join("ui-wallpaper.bin"), b"\x89PNG\r\n\x1a\n1234567890").unwrap();
        fs::write(data.join("key.json"), br#"{"id":"keep-me"}"#).unwrap();
        fs::write(data.join("cat/core.gz"), b"keep-core").unwrap();
        fs::write(devui.join("wallpaper.cfg"), b"dim=40\n").unwrap();

        let (gz, count) = export_backup(
            &data,
            Some(&devui),
            &BackupSelection::default(),
            "99999",
            "MU5120",
        )
        .unwrap();
        assert!(gz.starts_with(&[0x1f, 0x8b]));
        assert_eq!(count, 5);

        let info = inspect_backup(&gz).unwrap();
        assert_eq!(info.entry_count, 5);
        assert_eq!(info.model, "MU5120");

        // Reset settings + wallpaper + devui
        let mut reset_cats = BTreeSet::new();
        reset_cats.insert(ConfigCategory::Settings);
        reset_cats.insert(ConfigCategory::Wallpaper);
        reset_cats.insert(ConfigCategory::Devui);
        let reset = apply_reset(&data, Some(&devui), &reset_cats).unwrap();
        assert_eq!(reset.removed_count, 5);
        assert!(!data.join("wifi-repeater.json").exists());
        assert!(!data.join("future-plugin.json").exists());
        assert!(!data.join("cat/config.yaml").exists());
        // Protected files MUST remain untouched!
        assert_eq!(fs::read(data.join("key.json")).unwrap(), br#"{"id":"keep-me"}"#);
        assert_eq!(fs::read(data.join("cat/core.gz")).unwrap(), b"keep-core");

        // Empty category selection with no matching files must be rejected cleanly
        let only_cloud = BackupSelection {
            include_settings: false,
            include_wallpaper: false,
            include_devui: false,
            include_history: false,
            include_cloud: true,
        };
        assert!(export_backup(&data, Some(&devui), &only_cloud, "99999", "MU5120").is_err());

        // Preflight rejects mismatched categories before touching disk
        let mut only_history = BTreeSet::new();
        only_history.insert(ConfigCategory::History);
        assert!(preflight_restore(&data, Some(&devui), &gz, Some(&only_history)).is_err());
        assert_eq!(preflight_restore(&data, Some(&devui), &gz, None).unwrap(), 5);

        // Add a stale extra setting, then restore with replace_existing=true
        fs::write(data.join("stale-extra.json"), br#"{"old":1}"#).unwrap();
        let restored = apply_restore(&data, Some(&devui), &gz, None, true).unwrap();
        assert_eq!(restored.restored_count, 5);
        assert_eq!(restored.removed_count, 1);
        assert!(!data.join("stale-extra.json").exists());
        assert_eq!(
            fs::read_to_string(data.join("wifi-repeater.json")).unwrap(),
            r#"{"ssid":"Home5G"}"#
        );
        assert_eq!(
            fs::read_to_string(data.join("future-plugin.json")).unwrap(),
            r#"{"k":42}"#
        );
        assert_eq!(
            fs::read_to_string(devui.join("wallpaper.cfg")).unwrap(),
            "dim=40\n"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
