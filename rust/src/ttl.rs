//! Cellular egress TTL / IPv6 Hop Limit modifier & TCP congestion control tuner.
//!
//! Uses Linux netfilter `mangle POSTROUTING` (`TTL --ttl-set` / `HL --hl-set`)
//! scoped strictly to cellular WAN interfaces (`rmnet_data+`), without altering
//! LAN Wi-Fi or USB local packets. Optionally pauses Qualcomm IPA/SFE hardware
//! offload while TTL is active and automatically restores it when disabled.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const STORE_FILE: &str = "ttl-config.json";
const TTL_CHAIN: &str = "ZWRT_TTL_POST";
const CELL_IFACE_PATTERN: &str = "rmnet_data+";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TtlConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_ttl")]
    pub value: u8,
    #[serde(default)]
    pub disable_offload: bool,
    #[serde(default = "default_cc")]
    pub tcp_congestion: String,
}

fn default_ttl() -> u8 {
    64
}
fn default_cc() -> String {
    "default".to_owned()
}

impl Default for TtlConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            value: default_ttl(),
            disable_offload: false,
            tcp_congestion: default_cc(),
        }
    }
}

fn find_bin(candidates: &[&'static str]) -> Option<&'static str> {
    candidates.iter().copied().find(|p| Path::new(p).exists())
}

fn iptables_bin() -> Option<&'static str> {
    find_bin(&["/usr/sbin/iptables", "/sbin/iptables"])
}

fn ip6tables_bin() -> Option<&'static str> {
    find_bin(&["/usr/sbin/ip6tables", "/sbin/ip6tables"])
}

fn run_cmd(bin: &str, args: &[&str]) -> bool {
    Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn target_supported(proc_file: &str, target: &str) -> bool {
    fs::read_to_string(proc_file)
        .map(|s| s.lines().any(|line| line.trim() == target))
        .unwrap_or(false)
}

fn ttl_v4_supported() -> bool {
    iptables_bin().is_some() && target_supported("/proc/net/ip_tables_targets", "TTL")
}

fn hl_v6_supported() -> bool {
    ip6tables_bin().is_some() && target_supported("/proc/net/ip6_tables_targets", "HL")
}

fn has_offload_scripts() -> bool {
    Path::new("/usr/zte/zte_conf/scripts/ipacm_switch.sh").exists()
}

fn set_offload_enabled(enable: bool) {
    let arg = if enable { "on" } else { "off" };
    for script in [
        "/usr/zte/zte_conf/scripts/ipacm_switch.sh",
        "/usr/zte/zte_conf/scripts/sfe_switch.sh",
    ] {
        if Path::new(script).exists() {
            let _ = run_cmd("/bin/sh", &[script, arg]);
        }
    }
}

pub fn read_tcp_congestion_info() -> (String, Vec<String>, String) {
    let current = fs::read_to_string("/proc/sys/net/ipv4/tcp_congestion_control")
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    let available: Vec<String> =
        fs::read_to_string("/proc/sys/net/ipv4/tcp_available_congestion_control")
            .map(|s| s.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default();
    let qdisc = fs::read_to_string("/proc/sys/net/core/default_qdisc")
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    (current, available, qdisc)
}

fn cleanup_chains() {
    if let Some(ipt) = iptables_bin() {
        while run_cmd(
            ipt,
            &["-t", "mangle", "-D", "POSTROUTING", "-o", CELL_IFACE_PATTERN, "-j", TTL_CHAIN],
        ) {}
        let _ = run_cmd(ipt, &["-t", "mangle", "-F", TTL_CHAIN]);
        let _ = run_cmd(ipt, &["-t", "mangle", "-X", TTL_CHAIN]);
    }
    if let Some(ip6t) = ip6tables_bin() {
        while run_cmd(
            ip6t,
            &["-t", "mangle", "-D", "POSTROUTING", "-o", CELL_IFACE_PATTERN, "-j", TTL_CHAIN],
        ) {}
        let _ = run_cmd(ip6t, &["-t", "mangle", "-F", TTL_CHAIN]);
        let _ = run_cmd(ip6t, &["-t", "mangle", "-X", TTL_CHAIN]);
    }
}

fn jump_present() -> (bool, bool) {
    let v4 = iptables_bin().is_some_and(|ipt| {
        run_cmd(
            ipt,
            &["-t", "mangle", "-C", "POSTROUTING", "-o", CELL_IFACE_PATTERN, "-j", TTL_CHAIN],
        )
    });
    let v6 = ip6tables_bin().is_some_and(|ip6t| {
        run_cmd(
            ip6t,
            &["-t", "mangle", "-C", "POSTROUTING", "-o", CELL_IFACE_PATTERN, "-j", TTL_CHAIN],
        )
    });
    (v4, v6)
}

pub struct TtlStore {
    path: PathBuf,
    config: TtlConfig,
    boot_tcp_cc: String,
    offload_paused_by_us: bool,
    last_error: String,
}

impl TtlStore {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(STORE_FILE);
        let (boot_cc, _, _) = read_tcp_congestion_info();
        let config = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<TtlConfig>(&s).ok())
            .map(sanitize_config)
            .unwrap_or_default();
        Self {
            path,
            config,
            boot_tcp_cc: boot_cc,
            offload_paused_by_us: false,
            last_error: String::new(),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    fn persist(&self) -> Result<(), String> {
        let body = serde_json::to_vec_pretty(&self.config)
            .map_err(|e| format!("序列化 TTL 配置失败: {e}"))?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
        }
        let tmp = self.path.with_extension("tmp");
        fs::write(&tmp, &body).map_err(|e| format!("写入配置失败: {e}"))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        fs::rename(&tmp, &self.path).map_err(|e| format!("保存配置失败: {e}"))
    }

    pub fn teardown_runtime_for_reload(&mut self) {
        self.config.enabled = false;
        self.config.tcp_congestion = "default".to_owned();
        let _ = self.apply_runtime();
    }

    pub fn apply_runtime(&mut self) -> Result<(), String> {
        // 1) TCP congestion control
        let (_, avail, _) = read_tcp_congestion_info();
        if !avail.is_empty() {
            let target_cc = if self.config.tcp_congestion == "default" {
                self.boot_tcp_cc.clone()
            } else {
                self.config.tcp_congestion.clone()
            };
            if !target_cc.is_empty() && avail.iter().any(|a| a == &target_cc) {
                let _ = fs::write("/proc/sys/net/ipv4/tcp_congestion_control", target_cc.as_bytes());
            }
        }

        // 2) Cellular TTL / HL mangle rules
        cleanup_chains();
        if !self.config.enabled {
            if self.offload_paused_by_us {
                set_offload_enabled(true);
                self.offload_paused_by_us = false;
            }
            self.last_error.clear();
            return Ok(());
        }

        let sup_v4 = ttl_v4_supported();
        let sup_v6 = hl_v6_supported();
        if !sup_v4 && !sup_v6 {
            self.last_error = "当前内核不支持 iptables TTL / HL 目标".into();
            return Err(self.last_error.clone());
        }

        let val = self.config.value.to_string();
        if sup_v4 && let Some(ipt) = iptables_bin() {
            let _ = run_cmd(ipt, &["-t", "mangle", "-N", TTL_CHAIN]);
            let _ = run_cmd(ipt, &["-t", "mangle", "-F", TTL_CHAIN]);
            if !run_cmd(ipt, &["-t", "mangle", "-A", TTL_CHAIN, "-j", "TTL", "--ttl-set", &val])
                || !run_cmd(
                    ipt,
                    &[
                        "-t",
                        "mangle",
                        "-I",
                        "POSTROUTING",
                        "1",
                        "-o",
                        CELL_IFACE_PATTERN,
                        "-j",
                        TTL_CHAIN,
                    ],
                )
            {
                cleanup_chains();
                self.last_error = "应用 IPv4 TTL 规则失败".into();
                return Err(self.last_error.clone());
            }
        }
        if sup_v6 && let Some(ip6t) = ip6tables_bin() {
            let _ = run_cmd(ip6t, &["-t", "mangle", "-N", TTL_CHAIN]);
            let _ = run_cmd(ip6t, &["-t", "mangle", "-F", TTL_CHAIN]);
            if !run_cmd(ip6t, &["-t", "mangle", "-A", TTL_CHAIN, "-j", "HL", "--hl-set", &val])
                || !run_cmd(
                    ip6t,
                    &[
                        "-t",
                        "mangle",
                        "-I",
                        "POSTROUTING",
                        "1",
                        "-o",
                        CELL_IFACE_PATTERN,
                        "-j",
                        TTL_CHAIN,
                    ],
                )
            {
                // Keep IPv4 active even if v6 HL fails unexpectedly, but note warning.
                self.last_error = "IPv6 跳数限制规则应用失败（IPv4 已生效）".into();
            } else {
                self.last_error.clear();
            }
        } else {
            self.last_error.clear();
        }

        if self.config.disable_offload && has_offload_scripts() {
            set_offload_enabled(false);
            self.offload_paused_by_us = true;
        } else if !self.config.disable_offload && self.offload_paused_by_us {
            set_offload_enabled(true);
            self.offload_paused_by_us = false;
        }
        Ok(())
    }

    pub fn reconcile_runtime(&mut self) {
        if !self.config.enabled {
            return;
        }
        let (v4_ok, v6_ok) = jump_present();
        let need_v4 = ttl_v4_supported() && !v4_ok;
        let need_v6 = hl_v6_supported() && !v6_ok;
        if need_v4 || need_v6 {
            let _ = self.apply_runtime();
        }
    }

    pub fn update(&mut self, next: TtlConfig) -> Result<Value, String> {
        if next.value == 0 {
            return Err("TTL 数值必须在 1–255 之间".into());
        }
        let (_, avail, _) = read_tcp_congestion_info();
        let cc = next.tcp_congestion.trim().to_owned();
        if !cc.is_empty()
            && cc != "default"
            && !avail.is_empty()
            && !avail.iter().any(|a| a == &cc)
        {
            return Err(format!("不支持的 TCP 拥塞控制算法: {cc}"));
        }
        let prev = self.config.clone();
        self.config = sanitize_config(next);
        if let Err(e) = self.persist() {
            self.config = prev;
            return Err(e);
        }
        if let Err(e) = self.apply_runtime() {
            self.config = prev;
            let _ = self.persist();
            return Err(e);
        }
        Ok(self.view())
    }

    pub fn view(&self) -> Value {
        let sup_v4 = ttl_v4_supported();
        let sup_v6 = hl_v6_supported();
        let (active_v4, active_v6) = jump_present();
        let (cc_current, cc_available, default_qdisc) = read_tcp_congestion_info();
        json!({
            "supported": sup_v4 || sup_v6,
            "supported_v4": sup_v4,
            "supported_v6": sup_v6,
            "active_v4": active_v4,
            "active_v6": active_v6,
            "enabled": self.config.enabled,
            "value": self.config.value,
            "disable_offload": self.config.disable_offload,
            "offload_toggle_supported": has_offload_scripts(),
            "offload_paused": self.offload_paused_by_us,
            "iface_pattern": CELL_IFACE_PATTERN,
            "tcp_congestion": {
                "selected": self.config.tcp_congestion,
                "current": cc_current,
                "boot_default": self.boot_tcp_cc,
                "available": cc_available,
                "default_qdisc": default_qdisc,
                "supported": !cc_available.is_empty(),
            },
            "last_error": self.last_error,
        })
    }
}

fn sanitize_config(mut cfg: TtlConfig) -> TtlConfig {
    if cfg.value == 0 {
        cfg.value = 64;
    }
    let cc = cfg.tcp_congestion.trim();
    cfg.tcp_congestion = if cc.is_empty() {
        "default".to_owned()
    } else {
        cc.chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .take(32)
            .collect()
    };
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_ttl_and_congestion_config() {
        let cfg = sanitize_config(TtlConfig {
            enabled: true,
            value: 0,
            disable_offload: true,
            tcp_congestion: "bbr; rm -rf /".into(),
        });
        assert_eq!(cfg.value, 64);
        assert_eq!(cfg.tcp_congestion, "bbrrm-rf");
    }

    #[test]
    fn store_persists_cleanly() {
        let dir = std::env::temp_dir().join(format!("zwrt-ttl-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut store = TtlStore::load(&dir);
        assert!(!store.is_enabled());
        // Disabled update persists cleanly even without iptables on host.
        let view = store
            .update(TtlConfig {
                enabled: false,
                value: 65,
                disable_offload: false,
                tcp_congestion: "default".into(),
            })
            .unwrap();
        assert_eq!(view["value"], 65);
        let reloaded = TtlStore::load(&dir);
        assert_eq!(reloaded.config.value, 65);
        let _ = fs::remove_dir_all(&dir);
    }
}
