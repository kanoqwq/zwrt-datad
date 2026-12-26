//! Hardware direct-power (bypass) & charge-limit controller for U50 Pro.
//!
//! Uses ZTE's native `/sys/class/power/zte_power/status` node:
//! - `"2"` = hardware bypass / stop charging (`Not charging`, ~0 mA battery net
//!   current while USB VBUS directly supplies `VPH_PWR`).
//! - `"1"` = normal charging (`Charging`).
//!
//! Pure file I/O with zero subprocesses; piggybacks on the 15-second battery
//! monitor tick so U50 idle power/CPU guarantees remain untouched.

use crate::battery_history::{ChargeState, LiveSnapshot};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const DEFAULT_CONTROL_PATH: &str = "/sys/class/power/zte_power/status";
const CONFIG_FILE: &str = "charge-limit.json";

pub const STOP_MIN: i32 = 50;
pub const STOP_MAX: i32 = 100;
pub const START_MIN: i32 = 20;
pub const START_MAX: i32 = 95;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChargeMode {
    Off,
    Limit,
    Bypass,
}

impl ChargeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Limit => "limit",
            Self::Bypass => "bypass",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "off" => Some(Self::Off),
            "limit" => Some(Self::Limit),
            "bypass" => Some(Self::Bypass),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChargeConfig {
    pub mode: ChargeMode,
    pub stop_pct: i32,
    pub start_pct: i32,
    #[serde(default)]
    pub full_once: bool,
}

impl Default for ChargeConfig {
    fn default() -> Self {
        Self {
            mode: ChargeMode::Off,
            stop_pct: 80,
            start_pct: 70,
            full_once: false,
        }
    }
}

impl ChargeConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(STOP_MIN..=STOP_MAX).contains(&self.stop_pct) {
            return Err(format!("stop_pct must be between {STOP_MIN} and {STOP_MAX}"));
        }
        if !(START_MIN..=START_MAX).contains(&self.start_pct) {
            return Err(format!(
                "start_pct must be between {START_MIN} and {START_MAX}"
            ));
        }
        if self.start_pct >= self.stop_pct {
            return Err("start_pct must be lower than stop_pct".into());
        }
        Ok(())
    }
}

fn control_path() -> PathBuf {
    std::env::var_os("ZWRT_DATAD_ZTE_POWER_STATUS_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CONTROL_PATH))
}

fn path_writable(path: &Path) -> bool {
    OpenOptions::new().write(true).open(path).is_ok()
}

pub fn is_available() -> bool {
    path_writable(&control_path())
}

fn read_hw_status(path: &Path) -> String {
    fs::read_to_string(path)
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

fn write_hw_value(path: &Path, value: &str) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .map_err(|e| format!("open {} failed: {e}", path.display()))?;
    file.write_all(value.as_bytes())
        .map_err(|e| format!("write {} failed: {e}", path.display()))
}

pub struct ChargeControl {
    config_path: PathBuf,
    control_path: PathBuf,
    config: ChargeConfig,
    /// Latched hysteresis / active bypass intent.
    latched_stop: bool,
    /// Whether we have ever actively commanded bypass in this process.
    applied_bypass: bool,
}

impl ChargeControl {
    pub fn load(data_dir: &Path) -> Self {
        Self::load_with_control_path(data_dir, control_path())
    }

    pub fn load_with_control_path(data_dir: &Path, control_path: PathBuf) -> Self {
        let config_path = data_dir.join(CONFIG_FILE);
        let config = fs::read_to_string(&config_path)
            .ok()
            .and_then(|text| serde_json::from_str::<ChargeConfig>(&text).ok())
            .filter(|cfg| cfg.validate().is_ok())
            .unwrap_or_default();
        Self {
            config_path,
            control_path,
            config,
            latched_stop: false,
            applied_bypass: false,
        }
    }

    pub fn available(&self) -> bool {
        path_writable(&self.control_path)
    }

    fn save_config(&self) -> Result<(), String> {
        let data = serde_json::to_vec_pretty(&self.config)
            .map_err(|e| format!("serialize charge config failed: {e}"))?;
        let tmp = self.config_path.with_extension("json.tmp");
        let mut opts = OpenOptions::new();
        opts.create(true).write(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .map_err(|e| format!("create temp charge config failed: {e}"))?;
        f.write_all(&data)
            .and_then(|_| f.write_all(b"\n"))
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("write charge config failed: {e}"))?;
        drop(f);
        #[cfg(unix)]
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        fs::rename(&tmp, &self.config_path)
            .map_err(|e| format!("commit charge config failed: {e}"))?;
        Ok(())
    }

    /// Reconcile the hardware charger switch against the current policy and
    /// live battery telemetry. Safe to call repeatedly every 15 seconds.
    pub fn reconcile(&mut self, live: &LiveSnapshot, force_apply: bool) -> Result<(), String> {
        if !self.available() {
            self.latched_stop = false;
            return Ok(());
        }

        let mut config_changed = false;
        let is_full =
            live.st == Some(ChargeState::Full) || (live.online && live.pct.is_some_and(|p| p >= 100));
        let desired_stop = match self.config.mode {
            ChargeMode::Off => {
                if self.config.full_once {
                    self.config.full_once = false;
                    config_changed = true;
                }
                self.latched_stop = false;
                false
            }
            ChargeMode::Bypass => {
                if self.config.full_once {
                    if is_full {
                        self.config.full_once = false;
                        config_changed = true;
                        self.latched_stop = true;
                        true
                    } else {
                        self.latched_stop = false;
                        false
                    }
                } else {
                    self.latched_stop = true;
                    true
                }
            }
            ChargeMode::Limit => {
                if self.config.full_once {
                    if is_full {
                        self.config.full_once = false;
                        config_changed = true;
                        self.latched_stop = true;
                        true
                    } else {
                        self.latched_stop = false;
                        false
                    }
                } else if let Some(pct) = live.pct {
                    if pct >= self.config.stop_pct {
                        self.latched_stop = true;
                    } else if pct <= self.config.start_pct {
                        self.latched_stop = false;
                    }
                    self.latched_stop
                } else {
                    self.latched_stop
                }
            }
        };

        if config_changed {
            let _ = self.save_config();
        }

        let hw_status = read_hw_status(&self.control_path);
        let hw_is_bypass = hw_status.eq_ignore_ascii_case("Not charging");

        if desired_stop {
            if live.online && (force_apply || !hw_is_bypass) {
                write_hw_value(&self.control_path, "2\n")?;
                self.applied_bypass = true;
            }
        } else if force_apply || self.applied_bypass || (live.online && hw_is_bypass) {
            write_hw_value(&self.control_path, "1\n")?;
            self.applied_bypass = false;
        }

        Ok(())
    }

    pub fn update(
        &mut self,
        mode: ChargeMode,
        stop_pct: Option<i32>,
        start_pct: Option<i32>,
        live: &LiveSnapshot,
    ) -> Result<Value, String> {
        if !self.available() {
            return Err("charge control is unavailable on this device".into());
        }
        let next = ChargeConfig {
            mode,
            stop_pct: stop_pct.unwrap_or(self.config.stop_pct),
            start_pct: start_pct.unwrap_or(self.config.start_pct),
            full_once: if mode == ChargeMode::Off {
                false
            } else {
                self.config.full_once
            },
        };
        next.validate()?;
        let prev = self.config.clone();
        self.config = next;
        // Re-evaluate latch cleanly when user explicitly updates mode/thresholds.
        if self.config.mode == ChargeMode::Limit
            && let Some(pct) = live.pct
        {
            if pct >= self.config.stop_pct {
                self.latched_stop = true;
            } else if pct <= self.config.start_pct {
                self.latched_stop = false;
            }
        }
        if let Err(err) = self.save_config() {
            self.config = prev;
            return Err(err);
        }
        self.reconcile(live, true)?;
        Ok(self.snapshot(live))
    }

    pub fn set_full_once(&mut self, enabled: bool, live: &LiveSnapshot) -> Result<Value, String> {
        if !self.available() {
            return Err("charge control is unavailable on this device".into());
        }
        if enabled && self.config.mode == ChargeMode::Off {
            return Err("full_once requires limit or bypass mode".into());
        }
        let prev = self.config.full_once;
        self.config.full_once = enabled;
        if let Err(err) = self.save_config() {
            self.config.full_once = prev;
            return Err(err);
        }
        self.reconcile(live, true)?;
        Ok(self.snapshot(live))
    }

    pub fn is_bypass_holding(&self) -> bool {
        self.available()
            && self.config.mode != ChargeMode::Off
            && !self.config.full_once
            && self.latched_stop
    }

    pub fn snapshot(&self, live: &LiveSnapshot) -> Value {
        let available = self.available();
        let hw_status = if available {
            read_hw_status(&self.control_path)
        } else {
            String::new()
        };
        let bypass_active = available
            && live.online
            && (hw_status.eq_ignore_ascii_case("Not charging") || self.latched_stop)
            && self.config.mode != ChargeMode::Off
            && !self.config.full_once;

        json!({
            "available": available,
            "backend": if available { "zte_power_status" } else { "none" },
            "mode": self.config.mode.as_str(),
            "stop_pct": self.config.stop_pct,
            "start_pct": self.config.start_pct,
            "full_once": self.config.full_once,
            "bypass_active": bypass_active,
            "hw_status": hw_status,
            "pct": live.pct,
            "online": live.online,
            "ma": live.ma,
            "mv": live.mv,
            "mw": live.mw,
            "st": live.st.map(ChargeState::as_str),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_live(pct: i32, online: bool, st: ChargeState) -> LiveSnapshot {
        LiveSnapshot {
            present: true,
            pct: Some(pct),
            raw_pct: Some(pct),
            mv: Some(3950.0),
            ma: Some(if online { 200.0 } else { -300.0 }),
            mw: Some(if online { 790.0 } else { -1185.0 }),
            temp_dc: Some(300),
            online,
            st: Some(st),
            ..Default::default()
        }
    }

    #[test]
    fn validates_thresholds_and_hysteresis_and_persists() {
        let dir = std::env::temp_dir().join(format!(
            "zwrt-charge-ctl-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let ctrl_file = dir.join("zte_power_status");
        fs::write(&ctrl_file, "Charging\n").unwrap();

        let mut ctl = ChargeControl::load_with_control_path(&dir, ctrl_file.clone());
        assert!(ctl.available());

        // Reject start >= stop and out-of-range values
        assert!(ctl
            .update(ChargeMode::Limit, Some(80), Some(80), &mk_live(75, true, ChargeState::Charging))
            .is_err());
        assert!(ctl
            .update(ChargeMode::Limit, Some(40), Some(30), &mk_live(75, true, ChargeState::Charging))
            .is_err());

        // Enable limit 70..80 while at 75% -> stay charging ("1")
        let snap = ctl
            .update(ChargeMode::Limit, Some(80), Some(70), &mk_live(75, true, ChargeState::Charging))
            .unwrap();
        assert_eq!(snap["mode"], "limit");
        assert_eq!(fs::read_to_string(&ctrl_file).unwrap().trim(), "1");

        // Reach 80% -> enter bypass ("2")
        ctl.reconcile(&mk_live(80, true, ChargeState::Charging), false).unwrap();
        assert_eq!(fs::read_to_string(&ctrl_file).unwrap().trim(), "2");
        // Simulate kernel reporting "Not charging"
        fs::write(&ctrl_file, "Not charging\n").unwrap();

        // Drop to 74% (inside hysteresis band) -> keep bypass active
        ctl.reconcile(&mk_live(74, true, ChargeState::Plugged), false).unwrap();
        assert_eq!(fs::read_to_string(&ctrl_file).unwrap().trim(), "Not charging");

        // Drop to 70% -> resume charging ("1")
        ctl.reconcile(&mk_live(70, true, ChargeState::Plugged), false).unwrap();
        assert_eq!(fs::read_to_string(&ctrl_file).unwrap().trim(), "1");

        // Temporary full_once -> stays charging until Full, then auto-clears and bypasses
        ctl.set_full_once(true, &mk_live(85, true, ChargeState::Charging)).unwrap();
        assert_eq!(fs::read_to_string(&ctrl_file).unwrap().trim(), "1");
        ctl.reconcile(&mk_live(100, true, ChargeState::Full), false).unwrap();
        assert_eq!(fs::read_to_string(&ctrl_file).unwrap().trim(), "2");
        assert!(!ctl.config.full_once);

        // Reload from disk preserves config
        let reloaded = ChargeControl::load_with_control_path(&dir, ctrl_file.clone());
        assert_eq!(reloaded.config.mode, ChargeMode::Limit);
        assert_eq!(reloaded.config.stop_pct, 80);
        assert_eq!(reloaded.config.start_pct, 70);
        assert!(!reloaded.config.full_once);

        // Switch to bypass mode & simulate USB replug (kernel resets to Charging)
        let mut ctl2 = reloaded;
        ctl2.update(ChargeMode::Bypass, None, None, &mk_live(60, true, ChargeState::Charging))
            .unwrap();
        assert_eq!(fs::read_to_string(&ctrl_file).unwrap().trim(), "2");
        fs::write(&ctrl_file, "Charging\n").unwrap();
        ctl2.reconcile(&mk_live(60, true, ChargeState::Charging), false).unwrap();
        assert_eq!(fs::read_to_string(&ctrl_file).unwrap().trim(), "2");

        // Turn off -> immediately restores "1"
        ctl2.update(ChargeMode::Off, None, None, &mk_live(60, true, ChargeState::Plugged))
            .unwrap();
        assert_eq!(fs::read_to_string(&ctrl_file).unwrap().trim(), "1");

        let _ = fs::remove_dir_all(&dir);
    }
}
