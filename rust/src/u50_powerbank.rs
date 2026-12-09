//! U50 Pro USB-A reverse-charging (powerbank) controller backed by Silergy SY6991.
//!
//! Hardware sysfs interface (ZTE U50 Pro / MU5120):
//! - `/sys/class/power_supply/powerbank_zte/present_mbb` (`0`/`1`): USB-A load plugged in
//! - `/sys/class/power_supply/powerbank_zte/online_mbb` (`0`/`1`): USB-A actively discharging
//! - `/sys/class/power_supply/powerbank_zte/force_always_on` (`0`/`1`, rw): low-current mode
//!   (bypasses the 50 mA light-load auto-shutoff for earbuds / watches / USB accessories)
//! - `/sys/class/power/zte_power/pb_threshold` (`0`..`100`, rw): low-battery cutoff threshold (%)
//! - `/sys/class/power/zte_power/event_power_bank_status` (`0`/`1`, ro): OEM powerbank event
//! - `/sys/class/power_supply/powerbank_zte/ufp_protocol_support` (ro): fast-charge protocol mask
//! - `/sys/class/power_supply/powerbank_zte/policy` (ro): live 4-axis JEITA/SOC/temp/current policy
//! - `/sys/class/power_supply/powerbank_zte/batt_compensation` (ro): thermal window & avg power
//!
//! Pure file I/O with zero background polling or subprocesses (0% idle CPU).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const DEFAULT_PB_DIR: &str = "/sys/class/power_supply/powerbank_zte";
const DEFAULT_THRESHOLD_PATH: &str = "/sys/class/power/zte_power/pb_threshold";
const DEFAULT_EVENT_PATH: &str = "/sys/class/power/zte_power/event_power_bank_status";
const CONFIG_FILE: &str = "u50-powerbank.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub force_always_on: bool,
    #[serde(default)]
    pub pb_threshold: u8,
    #[serde(default = "default_true")]
    pub restore_on_boot: bool,
}

fn default_true() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            force_always_on: false,
            pb_threshold: 0,
            restore_on_boot: true,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct UpdateInput {
    pub force_always_on: Option<bool>,
    pub pb_threshold: Option<u8>,
    pub restore_on_boot: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PolicyRange {
    pub min: i32,
    pub max: i32,
    pub ilim_ma: i32,
    pub vlim_mv: i32,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PolicyAxis {
    pub key: String,
    pub label: String,
    pub unit: String,
    pub active_index: Option<usize>,
    pub active_ilim_ma: Option<i32>,
    pub active_vlim_mv: Option<i32>,
    pub ranges: Vec<PolicyRange>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ParsedPolicy {
    pub soc: Option<i32>,
    pub bat_temp: Option<i32>,
    pub batt_corrected_temp: Option<i32>,
    pub bat_current_ma: Option<i32>,
    pub ambient_temp: Option<i32>,
    pub effective_ilim_ma: Option<i32>,
    pub effective_vlim_mv: Option<i32>,
    pub top_vote_alive: Option<bool>,
    pub policy_votes: Vec<i32>,
    pub axes: Vec<PolicyAxis>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ThermalInfo {
    pub min_work_temp: Option<i32>,
    pub max_work_temp: Option<i32>,
    pub batt_power_avg_mw: Option<i32>,
}

#[derive(Clone, Debug)]
struct Paths {
    pb_dir: PathBuf,
    threshold_path: PathBuf,
    event_path: PathBuf,
}

impl Paths {
    fn from_env() -> Self {
        let pb_dir = std::env::var_os("ZWRT_DATAD_POWERBANK_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_PB_DIR));
        let threshold_path = std::env::var_os("ZWRT_DATAD_PB_THRESHOLD_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_THRESHOLD_PATH));
        let event_path = std::env::var_os("ZWRT_DATAD_PB_EVENT_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_EVENT_PATH));
        Self {
            pb_dir,
            threshold_path,
            event_path,
        }
    }

    fn force_always_on(&self) -> PathBuf {
        self.pb_dir.join("force_always_on")
    }

    fn present(&self) -> PathBuf {
        self.pb_dir.join("present_mbb")
    }

    fn online(&self) -> PathBuf {
        self.pb_dir.join("online_mbb")
    }

    fn ufp_protocol(&self) -> PathBuf {
        self.pb_dir.join("ufp_protocol_support")
    }

    fn policy(&self) -> PathBuf {
        self.pb_dir.join("policy")
    }

    fn batt_comp(&self) -> PathBuf {
        self.pb_dir.join("batt_compensation")
    }
}

fn path_writable(path: &Path) -> bool {
    OpenOptions::new().write(true).open(path).is_ok()
}

pub fn is_available() -> bool {
    let p = Paths::from_env();
    path_writable(&p.force_always_on()) && path_writable(&p.threshold_path)
}

fn read_trim(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

fn read_i32(path: &Path) -> Option<i32> {
    read_trim(path)?.parse::<i32>().ok()
}

fn write_sysfs(path: &Path, val: &str) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .map_err(|e| format!("open {} failed: {e}", path.display()))?;
    file.write_all(val.as_bytes())
        .map_err(|e| format!("write {} failed: {e}", path.display()))
}

pub fn parse_policy(raw: &str) -> ParsedPolicy {
    let mut out = ParsedPolicy::default();
    let mut ilim_ranges: Vec<(String, Vec<(i32, i32, i32)>)> = Vec::new();
    let mut vlim_ranges: Vec<(String, Vec<(i32, i32, i32)>)> = Vec::new();
    let mut active_ilim: Vec<(String, usize, i32)> = Vec::new();
    let mut active_vlim: Vec<(String, usize, i32)> = Vec::new();

    #[derive(Clone, Copy)]
    enum Section {
        None,
        Ilim,
        Vlim,
        Current,
    }
    let mut section = Section::None;
    let mut cur_key = String::new();

    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("******") && t.ends_with("******") {
            let name = t.trim_matches('*').trim();
            if name == "current policy" {
                section = Section::Current;
                cur_key.clear();
            } else if let Some(prefix) = name.strip_suffix("_ctrl_ilim") {
                section = Section::Ilim;
                cur_key = prefix.to_owned();
                ilim_ranges.push((cur_key.clone(), Vec::new()));
            } else if let Some(prefix) = name.strip_suffix("_ctrl_vlim") {
                section = Section::Vlim;
                cur_key = prefix.to_owned();
                vlim_ranges.push((cur_key.clone(), Vec::new()));
            } else {
                section = Section::None;
                cur_key.clear();
            }
            continue;
        }

        match section {
            Section::Ilim | Section::Vlim => {
                if t.starts_with("rise_hys") {
                    continue;
                }
                let nums: Vec<i32> = t
                    .split_whitespace()
                    .filter_map(|p| p.parse::<i32>().ok())
                    .collect();
                if nums.len() >= 3 {
                    let target = match section {
                        Section::Ilim => ilim_ranges.last_mut(),
                        Section::Vlim => vlim_ranges.last_mut(),
                        _ => None,
                    };
                    if let Some((_, list)) = target {
                        list.push((nums[0], nums[1], nums[2]));
                    }
                }
            }
            Section::Current => {
                if t.starts_with("soc=") {
                    for part in t.split(',') {
                        let kv: Vec<&str> = part.trim().splitn(2, '=').collect();
                        if kv.len() != 2 {
                            continue;
                        }
                        let v = kv[1].trim().parse::<i32>().ok();
                        match kv[0].trim() {
                            "soc" => out.soc = v,
                            "bat_temp" => out.bat_temp = v,
                            "batt_corrected_temp" => out.batt_corrected_temp = v,
                            "bat_current" => out.bat_current_ma = v,
                            "ambient" => out.ambient_temp = v,
                            _ => {}
                        }
                    }
                } else if let Some((lhs, rhs)) = t.split_once(':') {
                    let key = lhs.trim();
                    let val = rhs.trim();
                    if key == "TOP vote_for_alive" {
                        out.top_vote_alive = val.parse::<i32>().ok().map(|n| n != 0);
                    } else if key == "policy vote_for_alive" {
                        out.policy_votes = val
                            .split_whitespace()
                            .filter_map(|p| p.parse::<i32>().ok())
                            .collect();
                    } else if let Some(prefix) = key.strip_suffix("_ctrl_ilim") {
                        if let Some((idx, v)) = parse_index_value(val) {
                            active_ilim.push((prefix.to_owned(), idx, v));
                        }
                    } else if let Some(prefix) = key.strip_suffix("_ctrl_vlim") {
                        if let Some((idx, v)) = parse_index_value(val) {
                            active_vlim.push((prefix.to_owned(), idx, v));
                        }
                    }
                }
            }
            Section::None => {}
        }
    }

    let meta = [
        ("soc", "机身电量保护", "%"),
        ("temp", "电池温度保护", "℃"),
        ("bat_current", "电池放电电流保护", "mA"),
        ("ambient", "环境温度保护", "℃"),
    ];

    let mut eff_ilim: Option<i32> = None;
    let mut eff_vlim: Option<i32> = None;

    for (key, label, unit) in meta {
        let ilist = ilim_ranges
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_slice())
            .unwrap_or(&[]);
        let vlist = vlim_ranges
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_slice())
            .unwrap_or(&[]);
        let ai = active_ilim.iter().find(|(k, _, _)| k == key);
        let av = active_vlim.iter().find(|(k, _, _)| k == key);

        if let Some((_, _, v)) = ai {
            eff_ilim = Some(eff_ilim.map_or(*v, |cur| cur.min(*v)));
        }
        if let Some((_, _, v)) = av {
            eff_vlim = Some(eff_vlim.map_or(*v, |cur| cur.min(*v)));
        }

        let len = ilist.len().max(vlist.len());
        let mut ranges = Vec::with_capacity(len);
        for i in 0..len {
            let (min, max, ilim) = ilist.get(i).copied().unwrap_or((0, 0, 0));
            let vlim = vlist
                .get(i)
                .map(|r| r.2)
                .or_else(|| vlist.last().map(|r| r.2))
                .unwrap_or(0);
            ranges.push(PolicyRange {
                min,
                max,
                ilim_ma: ilim,
                vlim_mv: vlim,
            });
        }
        if !ranges.is_empty() || ai.is_some() || av.is_some() {
            out.axes.push(PolicyAxis {
                key: key.to_owned(),
                label: label.to_owned(),
                unit: unit.to_owned(),
                active_index: ai.map(|x| x.1).or_else(|| av.map(|x| x.1)),
                active_ilim_ma: ai.map(|x| x.2),
                active_vlim_mv: av.map(|x| x.2),
                ranges,
            });
        }
    }

    out.effective_ilim_ma = eff_ilim;
    out.effective_vlim_mv = eff_vlim;
    out
}

fn parse_index_value(s: &str) -> Option<(usize, i32)> {
    // Format: "index 3, value 2500"
    let mut idx = None;
    let mut val = None;
    for part in s.split(',') {
        let toks: Vec<&str> = part.split_whitespace().collect();
        if toks.len() >= 2 {
            match toks[0] {
                "index" => idx = toks[1].parse::<usize>().ok(),
                "value" => val = toks[1].parse::<i32>().ok(),
                _ => {}
            }
        }
    }
    Some((idx?, val?))
}

pub fn parse_batt_comp(raw: &str) -> ThermalInfo {
    let mut info = ThermalInfo::default();
    for line in raw.lines() {
        let t = line.trim();
        if t.contains("min_work_temp_threshold=") {
            for part in t.split(',') {
                if let Some((k, v)) = part.trim().split_once('=') {
                    let n = v.trim().parse::<i32>().ok();
                    match k.trim() {
                        "min_work_temp_threshold" => info.min_work_temp = n,
                        "max_work_temp_threshold" => info.max_work_temp = n,
                        _ => {}
                    }
                }
            }
        } else if let Some(rest) = t.strip_prefix("batt_power_avg=") {
            info.batt_power_avg_mw = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<i32>().ok());
        }
    }
    info
}

pub struct Store {
    config_path: PathBuf,
    paths: Paths,
    config: Config,
    has_saved_config: bool,
}

impl Store {
    pub fn load(data_dir: &Path) -> Self {
        Self::load_with_paths(data_dir, Paths::from_env())
    }

    fn load_with_paths(data_dir: &Path, paths: Paths) -> Self {
        let config_path = data_dir.join(CONFIG_FILE);
        let loaded = fs::read_to_string(&config_path)
            .ok()
            .and_then(|txt| serde_json::from_str::<Config>(&txt).ok())
            .filter(|c| c.pb_threshold <= 100);
        let has_saved_config = loaded.is_some();
        let config = loaded.unwrap_or_default();
        Self {
            config_path,
            paths,
            config,
            has_saved_config,
        }
    }

    pub fn available(&self) -> bool {
        path_writable(&self.paths.force_always_on()) && path_writable(&self.paths.threshold_path)
    }

    fn save_config(&self) -> Result<(), String> {
        if let Some(parent) = self.config_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create config dir failed: {e}"))?;
        }
        let body = serde_json::to_string_pretty(&self.config)
            .map_err(|e| format!("serialize config failed: {e}"))?;
        let tmp = self.config_path.with_extension("json.tmp");
        fs::write(&tmp, body.as_bytes()).map_err(|e| format!("write temp config failed: {e}"))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        fs::rename(&tmp, &self.config_path)
            .map_err(|e| format!("commit config failed: {e}"))?;
        Ok(())
    }

    pub fn apply_on_boot(&mut self) -> Result<(), String> {
        if !self.available() || !self.has_saved_config || !self.config.restore_on_boot {
            return Ok(());
        }
        write_sysfs(
            &self.paths.force_always_on(),
            if self.config.force_always_on { "1" } else { "0" },
        )?;
        write_sysfs(
            &self.paths.threshold_path,
            &self.config.pb_threshold.to_string(),
        )?;
        Ok(())
    }

    pub fn update(&mut self, input: UpdateInput) -> Result<Value, String> {
        if !self.available() {
            return Err("当前设备不支持 U50 Pro USB-A 供电管理".into());
        }
        let mut next = self.config.clone();
        // Sync current live hardware values before patching unspecified fields if never saved.
        if !self.has_saved_config {
            next.force_always_on = read_i32(&self.paths.force_always_on()).unwrap_or(0) != 0;
            next.pb_threshold = read_i32(&self.paths.threshold_path)
                .unwrap_or(0)
                .clamp(0, 100) as u8;
        }
        if let Some(v) = input.force_always_on {
            next.force_always_on = v;
        }
        if let Some(v) = input.pb_threshold {
            if v > 100 {
                return Err("低电量停止放电阈值必须在 0 到 100 之间".into());
            }
            next.pb_threshold = v;
        }
        if let Some(v) = input.restore_on_boot {
            next.restore_on_boot = v;
        }

        write_sysfs(
            &self.paths.force_always_on(),
            if next.force_always_on { "1" } else { "0" },
        )?;
        write_sysfs(&self.paths.threshold_path, &next.pb_threshold.to_string())?;

        self.config = next;
        self.has_saved_config = true;
        self.save_config()?;
        Ok(self.status_view())
    }

    pub fn status_view(&self) -> Value {
        let avail = self.available();
        let present = read_i32(&self.paths.present()).unwrap_or(0) != 0;
        let online = read_i32(&self.paths.online()).unwrap_or(0) != 0;
        let event_status = read_i32(&self.paths.event_path).unwrap_or(0);
        let force_always_on = read_i32(&self.paths.force_always_on())
            .map(|n| n != 0)
            .unwrap_or(self.config.force_always_on);
        let pb_threshold = read_i32(&self.paths.threshold_path)
            .map(|n| n.clamp(0, 100) as u8)
            .unwrap_or(self.config.pb_threshold);
        let ufp_protocol_support = read_i32(&self.paths.ufp_protocol()).unwrap_or(0);
        let policy = read_trim(&self.paths.policy())
            .map(|s| parse_policy(&s))
            .unwrap_or_default();
        let thermal = read_trim(&self.paths.batt_comp())
            .map(|s| parse_batt_comp(&s))
            .unwrap_or_default();

        json!({
            "available": avail,
            "chip": "Silergy SY6991",
            "data_capable": false,
            "present": present,
            "online": online,
            "event_status": event_status,
            "force_always_on": force_always_on,
            "pb_threshold": pb_threshold,
            "restore_on_boot": self.config.restore_on_boot,
            "ufp_protocol_support": ufp_protocol_support,
            "lightload_threshold_ma": 50,
            "max_output_current_ma": 2500,
            "max_output_voltage_mv": 12000,
            "policy": policy,
            "thermal": thermal,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("zwrt-pb-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_real_sy6991_policy() {
        let sample = "\
******soc_ctrl_ilim******
rise_hys 0 fall_hys 0
0 30 1000
31 49 2500
50 79 2500
80 100 2500
******soc_ctrl_vlim******
rise_hys 0 fall_hys 0
0 30 5000
31 49 12000
50 79 12000
80 100 12000
******temp_ctrl_ilim******
rise_hys 0 fall_hys 4
-50 4 0
5 51 2500
52 57 1000
58 60 0
******temp_ctrl_vlim******
rise_hys 0 fall_hys 4
-50 4 0
5 51 12000
52 57 12000
58 60 0
************current policy************
soc=80, bat_temp=20, batt_corrected_temp=20, bat_current=339, ambient=21
soc_ctrl_ilim: index 3, value 2500
soc_ctrl_vlim: index 3, value 12000
temp_ctrl_ilim: index 1, value 2500
temp_ctrl_vlim: index 1, value 12000
************current policy************
TOP vote_for_alive: 0
policy vote_for_alive: 1 1 1 1
";
        let p = parse_policy(sample);
        assert_eq!(p.soc, Some(80));
        assert_eq!(p.bat_temp, Some(20));
        assert_eq!(p.ambient_temp, Some(21));
        assert_eq!(p.effective_ilim_ma, Some(2500));
        assert_eq!(p.effective_vlim_mv, Some(12000));
        assert_eq!(p.top_vote_alive, Some(false));
        assert_eq!(p.policy_votes, vec![1, 1, 1, 1]);
        assert_eq!(p.axes.len(), 2);
        assert_eq!(p.axes[0].ranges.len(), 4);
        assert_eq!(p.axes[0].ranges[0].vlim_mv, 5000);
        assert_eq!(p.axes[0].active_index, Some(3));
    }

    #[test]
    fn round_trips_mock_sysfs_and_persistence() {
        let root = tmp_dir("roundtrip");
        let pb = root.join("pb");
        fs::create_dir_all(&pb).unwrap();
        fs::write(pb.join("force_always_on"), "0\n").unwrap();
        fs::write(pb.join("present_mbb"), "1\n").unwrap();
        fs::write(pb.join("online_mbb"), "1\n").unwrap();
        fs::write(pb.join("ufp_protocol_support"), "255\n").unwrap();
        fs::write(pb.join("policy"), "").unwrap();
        fs::write(
            pb.join("batt_compensation"),
            "min_work_temp_threshold=0, max_work_temp_threshold=58\nbatt_power_avg=4200 within the latest 120 seconds\n",
        )
        .unwrap();
        let thr = root.join("pb_threshold");
        let ev = root.join("event");
        fs::write(&thr, "0\n").unwrap();
        fs::write(&ev, "1\n").unwrap();

        let paths = Paths {
            pb_dir: pb.clone(),
            threshold_path: thr.clone(),
            event_path: ev.clone(),
        };
        let mut store = Store::load_with_paths(&root, paths.clone());
        assert!(store.available());
        let view = store
            .update(UpdateInput {
                force_always_on: Some(true),
                pb_threshold: Some(30),
                restore_on_boot: Some(true),
            })
            .unwrap();
        assert_eq!(view["force_always_on"], json!(true));
        assert_eq!(view["pb_threshold"], json!(30));
        assert_eq!(view["present"], json!(true));
        assert_eq!(view["thermal"]["max_work_temp"], json!(58));
        assert_eq!(view["thermal"]["batt_power_avg_mw"], json!(4200));

        // Simulate reboot resetting sysfs back to 0, then apply_on_boot restores saved settings
        fs::write(pb.join("force_always_on"), "0\n").unwrap();
        fs::write(&thr, "0\n").unwrap();
        let mut reloaded = Store::load_with_paths(&root, paths);
        reloaded.apply_on_boot().unwrap();
        assert_eq!(fs::read_to_string(pb.join("force_always_on")).unwrap(), "1");
        assert_eq!(fs::read_to_string(&thr).unwrap(), "30");
        let _ = fs::remove_dir_all(&root);
    }
}
