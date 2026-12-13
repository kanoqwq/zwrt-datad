//! CPU frequency, governor, core online status, and thermal zone monitor/tuner.
//!
//! Safely reads `/sys/devices/system/cpu/cpufreq/policy*`, `/sys/devices/system/cpu/cpu*/online`,
//! and `/sys/class/thermal/thermal_zone*`. Captures boot baseline defaults on first load so
//! users can always revert cleanly to stock behavior.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const STORE_FILE: &str = "cpu-tune.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyTarget {
    pub governor: Option<String>,
    pub min_khz: Option<u64>,
    pub max_khz: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuTuneConfig {
    #[serde(default)]
    pub persist: bool,
    #[serde(default)]
    pub policies: BTreeMap<String, PolicyTarget>,
    #[serde(default)]
    pub cores: BTreeMap<u32, bool>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PolicyInfo {
    pub id: String,
    pub cpus: String,
    pub driver: String,
    pub current_khz: Option<u64>,
    pub min_khz: Option<u64>,
    pub max_khz: Option<u64>,
    pub hw_min_khz: Option<u64>,
    pub hw_max_khz: Option<u64>,
    pub governor: String,
    pub governors: Vec<String>,
    pub frequencies: Vec<u64>,
    pub writable: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct CoreInfo {
    pub id: u32,
    pub online: bool,
    pub writable: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct TripPoint {
    pub id: u32,
    pub kind: String,
    pub temp_mc: i64,
    pub hysteresis_mc: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ThermalZoneInfo {
    pub id: String,
    pub name: String,
    pub temp_mc: i64,
    pub mode: String,
    pub policy: String,
    pub trips: Vec<TripPoint>,
}

fn read_trim(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trim(path)?.parse::<u64>().ok()
}

fn read_i64(path: &Path) -> Option<i64> {
    read_trim(path)?.parse::<i64>().ok()
}

fn is_writable(path: &Path) -> bool {
    fs::OpenOptions::new().write(true).open(path).is_ok()
}

pub fn scan_policies() -> Vec<PolicyInfo> {
    let root = Path::new("/sys/devices/system/cpu/cpufreq");
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("policy") {
            continue;
        }
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let current_khz = read_u64(&dir.join("scaling_cur_freq"))
            .or_else(|| read_u64(&dir.join("cpuinfo_cur_freq")));
        let min_khz = read_u64(&dir.join("scaling_min_freq"));
        let max_khz = read_u64(&dir.join("scaling_max_freq"));
        let hw_min_khz = read_u64(&dir.join("cpuinfo_min_freq")).or(min_khz);
        let hw_max_khz = read_u64(&dir.join("cpuinfo_max_freq")).or(max_khz);
        let governor = read_trim(&dir.join("scaling_governor")).unwrap_or_default();
        let governors: Vec<String> = read_trim(&dir.join("scaling_available_governors"))
            .map(|s| s.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default();
        let mut frequencies: Vec<u64> = read_trim(&dir.join("scaling_available_frequencies"))
            .map(|s| {
                s.split_whitespace()
                    .filter_map(|v| v.parse::<u64>().ok())
                    .collect()
            })
            .unwrap_or_default();
        frequencies.sort_unstable();
        frequencies.dedup();
        let cpus = read_trim(&dir.join("related_cpus"))
            .or_else(|| read_trim(&dir.join("affected_cpus")))
            .unwrap_or_else(|| name.trim_start_matches("policy").to_owned());
        let driver = read_trim(&dir.join("scaling_driver")).unwrap_or_default();
        let writable = is_writable(&dir.join("scaling_governor"))
            || is_writable(&dir.join("scaling_max_freq"));
        out.push(PolicyInfo {
            id: name,
            cpus,
            driver,
            current_khz,
            min_khz,
            max_khz,
            hw_min_khz,
            hw_max_khz,
            governor,
            governors,
            frequencies,
            writable,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn scan_cores() -> Vec<CoreInfo> {
    let root = Path::new("/sys/devices/system/cpu");
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(num_str) = name.strip_prefix("cpu") else {
            continue;
        };
        if num_str.is_empty() || !num_str.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(id) = num_str.parse::<u32>() else {
            continue;
        };
        let online_path = entry.path().join("online");
        let (online, writable) = if id == 0 {
            (true, false)
        } else if online_path.exists() {
            (
                read_u64(&online_path).map(|v| v != 0).unwrap_or(true),
                is_writable(&online_path),
            )
        } else {
            (true, false)
        };
        out.push(CoreInfo {
            id,
            online,
            writable,
        });
    }
    out.sort_by_key(|c| c.id);
    out
}

pub fn scan_thermal_zones() -> Vec<ThermalZoneInfo> {
    let root = Path::new("/sys/class/thermal");
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().into_owned();
        if !id.starts_with("thermal_zone") {
            continue;
        }
        let dir = entry.path();
        let Some(temp_mc) = read_i64(&dir.join("temp")) else {
            continue;
        };
        // Skip clearly bogus sentinel values (e.g. -273000 or > 180000 mC)
        if !(-40_000..=180_000).contains(&temp_mc) {
            continue;
        }
        let name = read_trim(&dir.join("type")).unwrap_or_else(|| id.clone());
        let mode = read_trim(&dir.join("mode")).unwrap_or_default();
        let policy = read_trim(&dir.join("policy")).unwrap_or_default();
        let mut trips = Vec::new();
        for idx in 0..16u32 {
            let t_path = dir.join(format!("trip_point_{idx}_temp"));
            let Some(t_mc) = read_i64(&t_path) else {
                continue;
            };
            let kind =
                read_trim(&dir.join(format!("trip_point_{idx}_type"))).unwrap_or_default();
            let hyst = read_i64(&dir.join(format!("trip_point_{idx}_hyst")));
            trips.push(TripPoint {
                id: idx,
                kind,
                temp_mc: t_mc,
                hysteresis_mc: hyst,
            });
        }
        out.push(ThermalZoneInfo {
            id,
            name,
            temp_mc,
            mode,
            policy,
            trips,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    out
}

pub struct CpuTuneStore {
    path: PathBuf,
    config: CpuTuneConfig,
    boot_policies: BTreeMap<String, PolicyTarget>,
    boot_cores: BTreeMap<u32, bool>,
}

impl CpuTuneStore {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(STORE_FILE);
        let mut boot_policies = BTreeMap::new();
        for p in scan_policies() {
            boot_policies.insert(
                p.id,
                PolicyTarget {
                    governor: if p.governor.is_empty() {
                        None
                    } else {
                        Some(p.governor)
                    },
                    min_khz: p.min_khz,
                    max_khz: p.max_khz,
                },
            );
        }
        let mut boot_cores = BTreeMap::new();
        for c in scan_cores() {
            if c.id > 0 {
                boot_cores.insert(c.id, c.online);
            }
        }
        let config = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<CpuTuneConfig>(&s).ok())
            .unwrap_or_default();
        Self {
            path,
            config,
            boot_policies,
            boot_cores,
        }
    }

    fn persist(&self) -> Result<(), String> {
        let body = serde_json::to_vec_pretty(&self.config)
            .map_err(|e| format!("序列化 CPU 配置失败: {e}"))?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
        }
        let tmp = self.path.with_extension("tmp");
        fs::write(&tmp, &body).map_err(|e| format!("写入配置失败: {e}"))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        fs::rename(&tmp, &self.path).map_err(|e| format!("保存配置失败: {e}"))
    }

    pub fn apply_on_boot(&self) {
        if !self.config.persist {
            return;
        }
        let _ = apply_targets(&self.config.policies, &self.config.cores);
    }

    pub fn apply(&mut self, next: CpuTuneConfig) -> Result<Value, String> {
        validate_targets(&next.policies, &next.cores)?;
        apply_targets(&next.policies, &next.cores)?;
        if next.persist {
            self.config = next;
            self.persist()?;
        } else {
            self.config.persist = false;
            self.config.policies.clear();
            self.config.cores.clear();
            let _ = fs::remove_file(&self.path);
        }
        Ok(self.view())
    }

    pub fn reset(&mut self) -> Result<Value, String> {
        apply_targets(&self.boot_policies, &self.boot_cores)?;
        self.config = CpuTuneConfig::default();
        let _ = fs::remove_file(&self.path);
        Ok(self.view())
    }

    pub fn view(&self) -> Value {
        let policies = scan_policies();
        let cores = scan_cores();
        let zones = scan_thermal_zones();
        json!({
            "supported": !policies.is_empty() || !zones.is_empty(),
            "persist": self.config.persist,
            "policies": policies,
            "cores": cores,
            "zones": zones,
        })
    }
}

fn validate_targets(
    policies: &BTreeMap<String, PolicyTarget>,
    cores: &BTreeMap<u32, bool>,
) -> Result<(), String> {
    let live = scan_policies();
    for (id, tgt) in policies {
        let Some(p) = live.iter().find(|x| &x.id == id) else {
            return Err(format!("未找到 CPU 策略 {id}"));
        };
        if let Some(ref gov) = tgt.governor
            && !p.governors.is_empty()
            && !p.governors.iter().any(|g| g == gov)
        {
            return Err(format!("策略 {id} 不支持调速器 {gov}"));
        }
        if let (Some(min_k), Some(max_k)) = (tgt.min_khz, tgt.max_khz)
            && min_k > max_k
        {
            return Err(format!("策略 {id} 最低频率不能高于最高频率"));
        }
        if let (Some(min_k), Some(hw_min)) = (tgt.min_khz, p.hw_min_khz)
            && min_k < hw_min
        {
            return Err(format!("策略 {id} 频率低于硬件下限"));
        }
        if let (Some(max_k), Some(hw_max)) = (tgt.max_khz, p.hw_max_khz)
            && max_k > hw_max
        {
            return Err(format!("策略 {id} 频率高于硬件上限"));
        }
    }
    if cores.get(&0) == Some(&false) {
        return Err("CPU0 必须保持在线".into());
    }
    Ok(())
}

fn apply_targets(
    policies: &BTreeMap<String, PolicyTarget>,
    cores: &BTreeMap<u32, bool>,
) -> Result<(), String> {
    for (&cpu_id, &online) in cores {
        if cpu_id == 0 {
            continue;
        }
        let path = PathBuf::from(format!("/sys/devices/system/cpu/cpu{cpu_id}/online"));
        if path.exists() {
            fs::write(&path, if online { b"1\n" } else { b"0\n" })
                .map_err(|e| format!("设置 CPU{cpu_id} 状态失败: {e}"))?;
        }
    }
    for (id, tgt) in policies {
        if !id.starts_with("policy")
            || !id[6..].chars().all(|c| c.is_ascii_digit())
            || id.len() > 12
        {
            continue;
        }
        let dir = PathBuf::from(format!("/sys/devices/system/cpu/cpufreq/{id}"));
        if !dir.is_dir() {
            continue;
        }
        if let Some(ref gov) = tgt.governor {
            fs::write(dir.join("scaling_governor"), format!("{gov}\n"))
                .map_err(|e| format!("设置 {id} 调速器失败: {e}"))?;
        }
        // Order min/max writes safely against current bounds to avoid EINVAL.
        let cur_max = read_u64(&dir.join("scaling_max_freq")).unwrap_or(u64::MAX);
        if let Some(max_k) = tgt.max_khz
            && max_k >= cur_max
        {
            fs::write(dir.join("scaling_max_freq"), format!("{max_k}\n"))
                .map_err(|e| format!("设置 {id} 最高频率失败: {e}"))?;
        }
        if let Some(min_k) = tgt.min_khz {
            fs::write(dir.join("scaling_min_freq"), format!("{min_k}\n"))
                .map_err(|e| format!("设置 {id} 最低频率失败: {e}"))?;
        }
        if let Some(max_k) = tgt.max_khz
            && max_k < cur_max
        {
            fs::write(dir.join("scaling_max_freq"), format!("{max_k}\n"))
                .map_err(|e| format!("设置 {id} 最高频率失败: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu0_cannot_be_disabled() {
        let mut cores = BTreeMap::new();
        cores.insert(0, false);
        assert!(validate_targets(&BTreeMap::new(), &cores).is_err());
    }

    #[test]
    fn cpu_store_loads_safely_on_any_host() {
        let dir = std::env::temp_dir().join(format!("zwrt-cpu-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let store = CpuTuneStore::load(&dir);
        let view = store.view();
        assert!(view.get("policies").is_some());
        assert!(view.get("zones").is_some());
        let _ = fs::remove_dir_all(&dir);
    }
}
