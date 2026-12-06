//! Persistent DHCP static address reservations (IP-MAC binding) backed by
//! dnsmasq's `conf-dir=/tmp/dnsmasq.d` + `dhcp-hostsfile`.
//!
//! Design goals:
//! - Safe failure mode: persistent rules live in `<data_dir>/static-leases.json`,
//!   while runtime dnsmasq drop-ins live in `/tmp/dnsmasq.d/` (tmpfs). If
//!   `zwrt-datad` is stopped or uninstalled, stock OEM DHCP continues normally
//!   and rebooting cleanly restores stock dynamic DHCP with zero residue.
//! - Zero-drop reloads: once the running `dnsmasq` has loaded our `conf-dir`
//!   entry pointing to `/tmp/zwrt-dhcp-hosts.conf`, subsequent edits update the
//!   hostsfile and send `SIGHUP` without restarting `dnsmasq`.
//! - Pre-flight validation: every rule is validated against the active LAN
//!   subnet, and `dnsmasq --test` is run before signaling/reloading.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    net::Ipv4Addr,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_STATIC_LEASES: usize = 64;
const STORE_FILENAME: &str = "static-leases.json";
const RUNTIME_CONF_PATH: &str = "/tmp/dnsmasq.d/zwrt-static-leases.conf";
const RUNTIME_HOSTS_PATH: &str = "/tmp/zwrt-dhcp-hosts.conf";
const DNSMASQ_MAIN_CONF: &str = "/tmp/dnsmasq.conf";
const DNSMASQ_CONF_DIR: &str = "/tmp/dnsmasq.d";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct StaticLease {
    pub mac: String,
    pub ip: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanSubnet {
    pub gateway: u32,
    pub mask: u32,
}

impl LanSubnet {
    pub fn parse(ip: &str, netmask: &str) -> Option<Self> {
        let gateway = u32::from(ip.parse::<Ipv4Addr>().ok()?);
        let mask = u32::from(netmask.parse::<Ipv4Addr>().ok()?);
        let host = !mask;
        if !(1..=30).contains(&mask.leading_ones()) || host & host.wrapping_add(1) != 0 {
            return None;
        }
        Some(Self { gateway, mask })
    }

    pub fn from_lan_view(view: &Value) -> Option<Self> {
        let ip = view.get("ip").and_then(Value::as_str)?;
        let netmask = view.get("netmask").and_then(Value::as_str)?;
        Self::parse(ip, netmask)
    }

    pub fn contains_host(&self, ip: Ipv4Addr) -> bool {
        let v = u32::from(ip);
        let net = self.gateway & self.mask;
        let bcast = net | !self.mask;
        (v & self.mask) == net && v != net && v != bcast && v != self.gateway
    }
}

#[derive(Default)]
pub struct Store {
    path: PathBuf,
    leases: Vec<StaticLease>,
    /// `(pid, proc_start_ticks)` of the dnsmasq process known to have loaded
    /// `RUNTIME_CONF_PATH` at startup, so later edits only need `SIGHUP`.
    loaded_dnsmasq: Option<(u32, u64)>,
}

pub fn normalize_mac(raw: &str) -> Option<String> {
    let trimmed = raw.trim().replace('-', ":");
    let parts: Vec<&str> = trimmed.split(':').collect();
    if parts.len() != 6 || parts.iter().any(|p| p.len() != 2) {
        return None;
    }
    let mut bytes = [0u8; 6];
    for (i, part) in parts.iter().enumerate() {
        bytes[i] = u8::from_str_radix(part, 16).ok()?;
    }
    // Reject all-zero, broadcast, and multicast MAC addresses.
    if bytes == [0; 6] || bytes == [0xff; 6] || (bytes[0] & 1) != 0 {
        return None;
    }
    Some(format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]
    ))
}

fn clean_name(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(48)
        .collect()
}

fn ip_sort_key(ip: &str) -> u32 {
    ip.parse::<Ipv4Addr>().map(u32::from).unwrap_or(u32::MAX)
}

fn sort_leases(leases: &mut [StaticLease]) {
    leases.sort_by(|a, b| {
        ip_sort_key(&a.ip)
            .cmp(&ip_sort_key(&b.ip))
            .then_with(|| a.mac.cmp(&b.mac))
    });
}

/// Check whether `/tmp/dnsmasq.conf` exists and includes `conf-dir=/tmp/dnsmasq.d`.
pub fn dnsmasq_supported() -> bool {
    let Ok(text) = fs::read_to_string(DNSMASQ_MAIN_CONF) else {
        return false;
    };
    text.lines()
        .any(|line| line.trim() == format!("conf-dir={DNSMASQ_CONF_DIR}"))
        && Path::new(DNSMASQ_CONF_DIR).is_dir()
}

fn format_hosts_file(leases: &[StaticLease], subnet: Option<LanSubnet>) -> String {
    let mut out = String::new();
    for entry in leases {
        let Ok(ip) = entry.ip.parse::<Ipv4Addr>() else {
            continue;
        };
        if let Some(sub) = subnet
            && !sub.contains_host(ip)
        {
            continue;
        }
        // Pure `<mac>,<ip>` avoids any dnsmasq hostname-character rejection
        // while keeping user-friendly remarks in static-leases.json.
        out.push_str(&entry.mac);
        out.push(',');
        out.push_str(&entry.ip);
        out.push('\n');
    }
    out
}

fn write_atomic_mode(path: &Path, content: &[u8], mode: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, content).map_err(|e| format!("write temp failed: {e}"))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))
        .map_err(|e| format!("chmod failed: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("rename failed: {e}"))
}

fn proc_start_ticks(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_comm = stat.rsplit_once(')')?.1;
    // Field 22 in /proc/pid/stat is index 19 after the closing `)` of comm.
    after_comm.split_whitespace().nth(19)?.parse::<u64>().ok()
}

/// Find the running main `dnsmasq` PID (`-C /tmp/dnsmasq.conf`), its start ticks,
/// and exact command line arguments.
fn find_main_dnsmasq() -> Option<(u32, u64, Vec<String>)> {
    let entries = fs::read_dir("/proc").ok()?;
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        let Ok(raw) = fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        if raw.is_empty() {
            continue;
        }
        let args: Vec<String> = raw
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        let is_dnsmasq = args
            .first()
            .and_then(|s| Path::new(s).file_name().and_then(|n| n.to_str()))
            == Some("dnsmasq");
        if !is_dnsmasq {
            continue;
        }
        let matches_main_conf = args
            .windows(2)
            .any(|w| w[0] == "-C" && w[1] == DNSMASQ_MAIN_CONF);
        if matches_main_conf {
            let ticks = proc_start_ticks(pid)?;
            return Some((pid, ticks, args));
        }
    }
    None
}

fn dnsmasq_binary() -> String {
    if Path::new("/usr/bin/dnsmasq").exists() {
        "/usr/bin/dnsmasq".into()
    } else if Path::new("/usr/sbin/dnsmasq").exists() {
        "/usr/sbin/dnsmasq".into()
    } else {
        "dnsmasq".into()
    }
}

fn test_dnsmasq_config() -> Result<(), String> {
    let status = Command::new(dnsmasq_binary())
        .args(["--test", "-C", DNSMASQ_MAIN_CONF])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("dnsmasq --test failed to run: {e}"))?;
    if status.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&status.stderr).trim().to_owned();
        Err(if err.is_empty() {
            "dnsmasq config syntax test failed".into()
        } else {
            err
        })
    }
}

fn reload_or_restart_dnsmasq(loaded: &mut Option<(u32, u64)>) -> Result<&'static str, String> {
    let Some((pid, ticks, args)) = find_main_dnsmasq() else {
        *loaded = None;
        return Ok("noop");
    };

    if *loaded == Some((pid, ticks)) {
        // Running dnsmasq already loaded `dhcp-hostsfile=/tmp/zwrt-dhcp-hosts.conf`;
        // SIGHUP hot-reloads the hostsfile with zero downtime.
        let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGHUP) };
        if rc == 0 {
            return Ok("sighup");
        }
    }

    // First time attaching `conf-dir` drop-in (or dnsmasq was restarted by OEM):
    // cleanly restart dnsmasq with its exact original argv so it reads `conf-dir`.
    let _ = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if !Path::new(&format!("/proc/{pid}")).exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if Path::new(&format!("/proc/{pid}")).exists() {
        let _ = unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        std::thread::sleep(Duration::from_millis(100));
    }

    let bin = dnsmasq_binary();
    let restart_args: Vec<&str> = if args.len() > 1 {
        args[1..].iter().map(String::as_str).collect()
    } else {
        vec!["-c", "300", "-C", DNSMASQ_MAIN_CONF, "-z"]
    };
    let status = Command::new(&bin)
        .args(&restart_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("dnsmasq restart failed: {e}"))?;
    if !status.success() {
        return Err(format!("dnsmasq exited with status {}", status));
    }

    // Wait briefly for daemonized dnsmasq PID to appear and record its identity.
    let wait_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < wait_deadline {
        if let Some((new_pid, new_ticks, _)) = find_main_dnsmasq() {
            *loaded = Some((new_pid, new_ticks));
            return Ok("restart");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    *loaded = None;
    Ok("restart")
}

impl Store {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(STORE_FILENAME);
        let mut leases = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<StaticLease>>(&s).ok())
            .unwrap_or_default();
        leases.retain_mut(|entry| {
            let Some(mac) = normalize_mac(&entry.mac) else {
                return false;
            };
            if entry.ip.parse::<Ipv4Addr>().is_err() {
                return false;
            }
            entry.mac = mac;
            entry.name = clean_name(&entry.name);
            true
        });
        sort_leases(&mut leases);
        leases.truncate(MAX_STATIC_LEASES);
        Self {
            path,
            leases,
            loaded_dnsmasq: None,
        }
    }

    fn persist(&self) -> Result<(), String> {
        let body = serde_json::to_vec_pretty(&self.leases)
            .map_err(|e| format!("serialize leases failed: {e}"))?;
        write_atomic_mode(&self.path, &body, 0o600)
    }

    pub fn view(&self, lan_view: &Value) -> Value {
        let subnet = LanSubnet::from_lan_view(lan_view);
        let supported = dnsmasq_supported() && subnet.is_some();
        let leases: Vec<Value> = self
            .leases
            .iter()
            .map(|entry| {
                let active = entry
                    .ip
                    .parse::<Ipv4Addr>()
                    .ok()
                    .is_some_and(|ip| subnet.is_some_and(|s| s.contains_host(ip)));
                json!({
                    "mac": entry.mac,
                    "ip": entry.ip,
                    "name": entry.name,
                    "active": active,
                })
            })
            .collect();
        json!({
            "supported": supported,
            "max": MAX_STATIC_LEASES,
            "ip": lan_view.get("ip").cloned().unwrap_or(Value::Null),
            "netmask": lan_view.get("netmask").cloned().unwrap_or(Value::Null),
            "dhcp_start": lan_view.get("dhcp_start").cloned().unwrap_or(Value::Null),
            "dhcp_end": lan_view.get("dhcp_end").cloned().unwrap_or(Value::Null),
            "leases": leases,
        })
    }

    /// Synchronize saved static leases to `/tmp/dnsmasq.d/` and reload dnsmasq.
    /// Safe no-op when dnsmasq `conf-dir` is absent (e.g. non-U50 / host tests).
    pub fn apply_runtime(&mut self, subnet: Option<LanSubnet>) -> Result<&'static str, String> {
        if !dnsmasq_supported() {
            return Ok("noop");
        }
        let hosts_body = format_hosts_file(&self.leases, subnet);
        let conf_path = Path::new(RUNTIME_CONF_PATH);
        let hosts_path = Path::new(RUNTIME_HOSTS_PATH);

        if hosts_body.is_empty() {
            let had_conf = conf_path.exists();
            let _ = fs::remove_file(conf_path);
            let _ = fs::remove_file(hosts_path);
            if had_conf {
                // Re-write empty hostsfile or restart dnsmasq cleanly so removed
                // reservations stop being served.
                return reload_or_restart_dnsmasq(&mut self.loaded_dnsmasq);
            }
            return Ok("noop");
        }

        let prev_conf = fs::read(conf_path).ok();
        let prev_hosts = fs::read(hosts_path).ok();

        write_atomic_mode(hosts_path, hosts_body.as_bytes(), 0o644)?;
        let conf_content = format!("dhcp-hostsfile={RUNTIME_HOSTS_PATH}\n");
        write_atomic_mode(conf_path, conf_content.as_bytes(), 0o644)?;

        if let Err(err) = test_dnsmasq_config() {
            // Roll back immediately so dnsmasq is never left with an invalid drop-in.
            match prev_conf {
                Some(b) => {
                    let _ = write_atomic_mode(conf_path, &b, 0o644);
                }
                None => {
                    let _ = fs::remove_file(conf_path);
                }
            }
            match prev_hosts {
                Some(b) => {
                    let _ = write_atomic_mode(hosts_path, &b, 0o644);
                }
                None => {
                    let _ = fs::remove_file(hosts_path);
                }
            }
            return Err(err);
        }

        reload_or_restart_dnsmasq(&mut self.loaded_dnsmasq)
    }

    /// Add or update a static lease for `mac` and apply immediately.
    pub fn upsert(
        &mut self,
        mac_raw: &str,
        ip_raw: &str,
        name_raw: &str,
        subnet: LanSubnet,
    ) -> Result<(&'static str, StaticLease), &'static str> {
        let mac = normalize_mac(mac_raw).ok_or("invalid_mac")?;
        let ip_parsed = ip_raw
            .trim()
            .parse::<Ipv4Addr>()
            .map_err(|_| "invalid_static_ip")?;
        if !subnet.contains_host(ip_parsed) {
            return Err("static_ip_out_of_subnet");
        }
        let ip = ip_parsed.to_string();
        if self.leases.iter().any(|e| e.ip == ip && e.mac != mac) {
            return Err("duplicate_static_ip");
        }
        let name = clean_name(name_raw);
        let existing_idx = self.leases.iter().position(|e| e.mac == mac);
        if existing_idx.is_none() && self.leases.len() >= MAX_STATIC_LEASES {
            return Err("too_many_static_leases");
        }
        let entry = StaticLease {
            mac: mac.clone(),
            ip: ip.clone(),
            name,
        };
        let prev = self.leases.clone();
        if let Some(idx) = existing_idx {
            self.leases[idx] = entry.clone();
        } else {
            self.leases.push(entry.clone());
        }
        sort_leases(&mut self.leases);

        if self.persist().is_err() {
            self.leases = prev;
            return Err("static_lease_save_failed");
        }
        match self.apply_runtime(Some(subnet)) {
            Ok(mode) => Ok((mode, entry)),
            Err(_) => {
                self.leases = prev;
                let _ = self.persist();
                Err("dnsmasq_apply_failed")
            }
        }
    }

    /// Remove a static lease by MAC address and apply immediately.
    pub fn remove(
        &mut self,
        mac_raw: &str,
        subnet: Option<LanSubnet>,
    ) -> Result<(&'static str, bool), &'static str> {
        let mac = normalize_mac(mac_raw).ok_or("invalid_mac")?;
        let prev = self.leases.clone();
        let before = self.leases.len();
        self.leases.retain(|e| e.mac != mac);
        if self.leases.len() == before {
            return Ok(("noop", false));
        }
        if self.persist().is_err() {
            self.leases = prev;
            return Err("static_lease_save_failed");
        }
        match self.apply_runtime(subnet) {
            Ok(mode) => Ok((mode, true)),
            Err(_) => {
                self.leases = prev;
                let _ = self.persist();
                Err("dnsmasq_apply_failed")
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.leases.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_mac_and_subnet_rules() {
        assert_eq!(
            normalize_mac("AA-BB-CC-DD-EE-FF"),
            Some("aa:bb:cc:dd:ee:ff".into())
        );
        // Reject broadcast, zero, and multicast (odd first octet).
        assert_eq!(normalize_mac("ff:ff:ff:ff:ff:ff"), None);
        assert_eq!(normalize_mac("00:00:00:00:00:00"), None);
        assert_eq!(normalize_mac("01:00:5e:00:00:01"), None);
        assert_eq!(normalize_mac("not-a-mac"), None);

        let sub = LanSubnet::parse("192.168.0.1", "255.255.255.0").unwrap();
        assert!(sub.contains_host("192.168.0.100".parse().unwrap()));
        assert!(!sub.contains_host("192.168.0.1".parse().unwrap())); // gateway
        assert!(!sub.contains_host("192.168.0.0".parse().unwrap())); // network
        assert!(!sub.contains_host("192.168.0.255".parse().unwrap())); // broadcast
        assert!(!sub.contains_host("192.168.1.10".parse().unwrap())); // other subnet
    }

    #[test]
    fn store_persists_deduplicates_and_formats_hostsfile() {
        let dir = std::env::temp_dir().join(format!(
            "zwrt-static-leases-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let sub = LanSubnet::parse("192.168.0.1", "255.255.255.0").unwrap();

        let mut store = Store::load(&dir);
        store
            .upsert("3E:DD:93:89:92:27", "192.168.0.180", "Xiaomi 17 Pro", sub)
            .unwrap();
        store
            .upsert("b8:d4:bc:0c:35:23", "192.168.0.50", "工作电脑", sub)
            .unwrap();
        // Duplicate IP for different MAC must fail.
        assert_eq!(
            store
                .upsert("02:11:22:33:44:55", "192.168.0.50", "Conflict", sub)
                .unwrap_err(),
            "duplicate_static_ip"
        );
        // Same MAC updating IP succeeds.
        store
            .upsert("3e:dd:93:89:92:27", "192.168.0.181", "手机", sub)
            .unwrap();

        let reloaded = Store::load(&dir);
        assert_eq!(reloaded.leases.len(), 2);
        // Sorted by IPv4 numeric order (.50 before .181).
        assert_eq!(reloaded.leases[0].ip, "192.168.0.50");
        assert_eq!(reloaded.leases[1].ip, "192.168.0.181");
        assert_eq!(reloaded.leases[1].name, "手机");

        let body = format_hosts_file(&reloaded.leases, Some(sub));
        assert_eq!(
            body,
            "b8:d4:bc:0c:35:23,192.168.0.50\n3e:dd:93:89:92:27,192.168.0.181\n"
        );

        // Subnet change skips out-of-subnet leases cleanly.
        let other = LanSubnet::parse("192.168.8.1", "255.255.255.0").unwrap();
        assert_eq!(format_hosts_file(&reloaded.leases, Some(other)), "");

        let mut store2 = reloaded;
        let (_, removed) = store2.remove("3e:dd:93:89:92:27", Some(sub)).unwrap();
        assert!(removed);
        assert_eq!(Store::load(&dir).leases.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
