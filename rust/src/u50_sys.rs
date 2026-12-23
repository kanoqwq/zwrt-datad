//! Kernel-level readers for the U50 collector.
//!
//! The U50 firmware has no ubus/uci, but it is an ordinary Linux system: CPU,
//! memory, thermal zones, battery, interfaces and Wi-Fi stations are read from
//! procfs/sysfs and the stock `ip`/`iw` tools, using the same `/state` shapes
//! as the ZWRT collector. Every path can be redirected with
//! `ZWRT_DATAD_U50_ROOT` for fixture tests.
use crate::command;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_ZONES: usize = 64;
const MAX_CLIENTS: usize = 32;
/// Thermal zones that report a valid reading are always in this range.
const TEMP_MIN_MILLI: i64 = -40_000;
const TEMP_MAX_MILLI: i64 = 150_000;

fn at(path: &str) -> PathBuf {
    let root = std::env::var("ZWRT_DATAD_U50_ROOT").unwrap_or_default();
    PathBuf::from(format!("{}{path}", root.trim_end_matches('/')))
}

fn read(path: &str) -> Option<String> {
    fs::read_to_string(at(path))
        .ok()
        .map(|value| value.trim().to_owned())
}

fn read_i64(path: &str) -> Option<i64> {
    read(path)?.parse().ok()
}

fn tool(env: &str, default: &str) -> String {
    std::env::var(env).unwrap_or_else(|_| default.into())
}

/// `(name, milli-degrees)` for every plausible temperature sensor.
///
/// Unavailable sensors read `-273000` or fail with EINVAL, the PMIC exposes
/// current/voltage "level" pseudo-zones, and each SoC sensor is duplicated as
/// `-usr`/`-lowf`; none of those are temperatures worth reporting.
pub fn thermal_zones() -> Vec<(String, i64)> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(at("/sys/class/thermal")) else {
        return out;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("thermal_zone"))
        .collect();
    names.sort_by_key(|name| {
        name.trim_start_matches("thermal_zone")
            .parse::<u32>()
            .unwrap_or(u32::MAX)
    });
    for name in names {
        let base = format!("/sys/class/thermal/{name}");
        let Some(kind) = read(&format!("{base}/type")) else {
            continue;
        };
        // `vbat` reports battery voltage in mV, `socd` a shutdown counter in
        // impossible milli-degrees, and the mmWave beamer floats high on
        // sub-6-only hardware (sdxlemur/U50 Pro); none are temperatures.
        if kind.contains("-lvl")
            || kind.ends_with("-lowf")
            || matches!(
                kind.as_str(),
                "battery_zte" | "vbat" | "socd" | "modem-beamer-usr"
            )
        {
            continue;
        }
        let Some(milli) = read_i64(&format!("{base}/temp"))
            .filter(|v| (TEMP_MIN_MILLI..=TEMP_MAX_MILLI).contains(v))
        else {
            continue;
        };
        out.push((kind, milli));
        if out.len() == MAX_ZONES {
            break;
        }
    }
    out
}

pub fn cpu_celsius(zones: &[(String, i64)]) -> Option<i64> {
    // sdxlemur (U50 Pro) exposes the AP core as `cpuss-0-usr` and the modem
    // DSP as `mdmq6-0-usr` instead of the sdxprairie (U50S) `cpu0-0-usr`.
    [
        "cpu0-0-usr",
        "cpuss-0-usr",
        "mdmq6-0-usr",
        "mdm-core-0-usr",
        "mdm-q6-usr",
    ]
    .iter()
    .find_map(|wanted| zones.iter().find(|(name, _)| name == wanted))
    .map(|(_, milli)| (milli + 500) / 1000)
}

pub fn thermal_block(zones: &[(String, i64)]) -> Value {
    let list: Vec<Value> = zones
        .iter()
        .map(|(name, milli)| json!({"name":name,"celsius":*milli as f64 / 1000.0}))
        .collect();
    let mut out = json!({"zones":list});
    if let Some(cpu) = cpu_celsius(zones) {
        out["cpu_celsius"] = json!(cpu);
    }
    out
}

pub fn runtime_zones(zones: &[(String, i64)]) -> Value {
    Value::Array(
        zones
            .iter()
            .map(|(name, milli)| json!({"type":name,"temp_milli":milli}))
            .collect(),
    )
}

/// `system` block: uptime, memory, hostname and the OS build.
pub fn system_block(cpu_usage_pct: Option<i64>, cpu_celsius: Option<i64>) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(uptime) =
        read("/proc/uptime").and_then(|v| v.split_whitespace().next()?.parse::<f64>().ok())
    {
        out.insert("uptime".into(), json!(uptime as i64));
    }
    let mut mem = BTreeMap::new();
    for line in read("/proc/meminfo").unwrap_or_default().lines() {
        if let Some((key, rest)) = line.split_once(':')
            && let Some(kb) = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
        {
            mem.insert(key.to_owned(), kb.saturating_mul(1024));
        }
    }
    let total = mem.get("MemTotal").copied().unwrap_or_default();
    let available = mem.get("MemAvailable").copied().unwrap_or_default();
    if total > 0 {
        out.insert("mem_total".into(), json!(total));
        out.insert("mem_avail".into(), json!(available));
        out.insert(
            "mem_used_pct".into(),
            json!(total.saturating_sub(available) * 100 / total),
        );
    }
    if let Some(value) = cpu_usage_pct {
        out.insert("cpu_usage".into(), json!(value));
    }
    if let Some(value) = cpu_celsius {
        out.insert("cpu_temp".into(), json!(value));
    }
    if let Some(hostname) = read("/proc/sys/kernel/hostname").filter(|v| !v.is_empty()) {
        out.insert("hostname".into(), json!(hostname));
    }
    let os_name = read("/etc/os-release")
        .map(|text| os_release(&text))
        .filter(|v| !v.is_empty());
    let kernel = read("/proc/sys/kernel/osrelease").unwrap_or_default();
    let fw = match (os_name, kernel.is_empty()) {
        (Some(name), false) => format!("{name} (Linux {kernel})"),
        (Some(name), true) => name,
        (None, false) => format!("Linux {kernel}"),
        (None, true) => String::new(),
    };
    if !fw.is_empty() {
        out.insert("fw".into(), json!(fw));
    }
    out
}

fn os_release(text: &str) -> String {
    let get = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches('"').to_owned())
            .unwrap_or_default()
    };
    let pretty = get("PRETTY_NAME");
    if !pretty.is_empty() {
        return pretty;
    }
    format!("{} {}", get("NAME"), get("VERSION"))
        .trim()
        .to_owned()
}

/// Battery details beyond the OEM `cfg` percentage/temperature: measured
/// voltage/current, charger presence and health from the power-supply class.
pub fn battery_extra() -> Map<String, Value> {
    battery_extra_with(|name, file| read(&format!("/sys/class/power_supply/{name}/{file}")))
}

/// Notification-only sample, without the voltage/current/thermal reads needed
/// by a foreground system page. Prefer the OEM's calibrated percentage.
pub(crate) fn power_battery() -> Option<Value> {
    power_battery_with(|name, file| read(&format!("/sys/class/power_supply/{name}/{file}")))
}

pub(crate) fn calibrated_percent() -> Option<i64> {
    read_i64("/sys/class/power_supply/battery_zte/capacity_mbb")
        .filter(|value| (0..=100).contains(value))
}

fn power_battery_with(ps: impl Fn(&str, &str) -> Option<String>) -> Option<Value> {
    // Standard capacity can differ from the OEM's calibrated percentage.
    // Without calibration, the caller retains its legacy cfg-based source.
    let percent = ps("battery_zte", "capacity_mbb")?
        .parse::<i64>()
        .ok()
        .filter(|value| (0..=100).contains(value))?;
    let (status, charging) = ["battery_zte", "battery"].iter().find_map(|s| {
        let text = ps(s, "status")?;
        Some((text.clone(), charging_status(&text)?))
    })?;
    Some(json!({"percent":percent,"charging":charging,"status":status}))
}

/// Match the mainline `battery.charging` contract (Linux power-supply status),
/// rather than turning every state other than charging into discharging.
fn charging_status(text: &str) -> Option<i64> {
    match text.trim() {
        "Unknown" => Some(0),
        "Charging" => Some(1),
        "Discharging" => Some(2),
        "Not charging" => Some(3),
        "Full" => Some(4),
        _ => None,
    }
}

fn battery_extra_with(ps: impl Fn(&str, &str) -> Option<String>) -> Map<String, Value> {
    let mut out = Map::new();
    let ps_i64 = |name: &str, file: &str| ps(name, file)?.parse::<i64>().ok();
    if let Some(online) = ps_i64("battery_zte", "online") {
        out.insert("online".into(), json!(online));
    }
    if let Some(health) = ps("battery_zte", "health").or_else(|| ps("battery", "health")) {
        out.insert("health".into(), json!(i64::from(health == "Good")));
        out.insert("health_text".into(), json!(health));
    }
    let primary_status = ps("battery_zte", "status");
    let fallback_status = ps("battery", "status");
    let recognized = primary_status
        .as_ref()
        .and_then(|status| charging_status(status).map(|value| (status, value)))
        .or_else(|| {
            fallback_status
                .as_ref()
                .and_then(|status| charging_status(status).map(|value| (status, value)))
        });
    let charging_code = recognized.as_ref().map(|(_, code)| *code);
    if let Some((status, value)) = recognized {
        out.insert("charging".into(), json!(value));
        out.insert("status".into(), json!(status));
    } else if let Some(status) = primary_status.or(fallback_status) {
        // Keep diagnostic text without asserting a known charging state.
        out.insert("status".into(), json!(status));
    }
    let presence = [
        ("charger_zte", "present"),
        ("usb", "present"),
        ("usb", "online"),
    ]
    .iter()
    .find_map(|(name, file)| ps_i64(name, file).filter(|value| matches!(value, 0 | 1)));
    if let Some(present) = presence {
        out.insert("charger_connect".into(), json!(present));
    }
    if let Some(kind) = ps("charger_zte", "type") {
        out.insert("charger_type_name".into(), json!(kind));
    }
    if let Some(value) = ps_i64("usb", "voltage_now") {
        out.insert("chg_uv".into(), json!(value));
    }
    // U50 Pro exposes measured USB input current as current_now (microamps).
    // Retain input_current_now for older firmware; neither a current limit
    // nor the battery's net current is a substitute for this measurement.
    if let Some(value) = ps_i64("usb", "current_now")
        .filter(|value| *value >= 0)
        .or_else(|| ps_i64("usb", "input_current_now").filter(|value| *value >= 0))
    {
        out.insert("chg_ua".into(), json!(value));
    }
    if let Some(value) = ps_i64("battery", "voltage_now") {
        out.insert("bat_uv".into(), json!(value));
    }
    // Same sign convention as the ZWRT collector: positive while charging.
    // The fuel-gauge node already follows it. The sign of the `battery` node
    // varies by firmware (negative while charging on sdxprairie/U50S, positive
    // on sdxlemur/U50 Pro), so it is normalised against the recognized state
    // (1 = charging, 2 = discharging).
    let bat_current = ps_i64("bms", "current_now").or_else(|| {
        let value = ps_i64("battery", "current_now")?;
        match charging_code {
            Some(1) => Some(value.abs()),
            Some(2) => Some(-value.abs()),
            _ => Some(value),
        }
    });
    if let Some(value) = bat_current {
        out.insert("bat_ua".into(), json!(value));
    }
    if let Some(value) = ps_i64("battery", "cycle_count") {
        out.insert("cycle_count".into(), json!(value));
    }
    if let Some(value) = ps_i64("battery_zte", "nominal_capacity_mah_mbb")
        .or_else(|| ps_i64("battery", "charge_full").map(|v| v / 1000))
    {
        out.insert("capacity_mah".into(), json!(value));
    }
    out
}

fn parse_addr(text: &str) -> Option<(IpAddr, u32)> {
    let (address, prefix) = text.split_once('/')?;
    Some((address.parse().ok()?, prefix.parse().ok()?))
}

/// Fetch all interfaces once, rather than forking ip separately for LAN, WAN4
/// and WAN6. Family, interface and scope filtering stay identical.
async fn address_dump() -> String {
    let program = tool("ZWRT_DATAD_U50_IP_BIN", "/sbin/ip");
    let Ok(raw) = command::run(&program, ["-o", "addr", "show"], Duration::from_secs(2)).await
    else {
        return String::new();
    };
    String::from_utf8_lossy(&raw).into_owned()
}

fn addresses_for(text: &str, dev: &str, v4: bool) -> Vec<Value> {
    text.lines()
        .filter(|line| {
            line.split_whitespace()
                .nth(1)
                .is_some_and(|name| name.split('@').next() == Some(dev))
        })
        .flat_map(|line| parse_addresses(line, v4))
        .take(4)
        .collect()
}

fn parse_addresses(text: &str, v4: bool) -> Vec<Value> {
    let want = if v4 { "inet" } else { "inet6" };
    let mut out = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let Some(pos) = fields.iter().position(|f| *f == want) else {
            continue;
        };
        let global = fields
            .iter()
            .position(|f| *f == "scope")
            .and_then(|i| fields.get(i + 1))
            == Some(&"global");
        let Some((address, mask)) = fields.get(pos + 1).and_then(|v| parse_addr(v)) else {
            continue;
        };
        if global && address.is_ipv4() == v4 {
            out.push(json!({"address":address.to_string(),"mask":mask}));
        }
        if out.len() == 4 {
            break;
        }
    }
    out
}

fn iface_up(dev: &str) -> bool {
    read(&format!("/sys/class/net/{dev}/flags"))
        .and_then(|v| i64::from_str_radix(v.trim_start_matches("0x"), 16).ok())
        .is_some_and(|flags| flags & 1 == 1)
}

fn dns_list(cfg: &BTreeMap<String, String>, keys: &[&str]) -> Vec<Value> {
    keys.iter()
        .filter_map(|key| cfg.get(*key))
        .filter_map(|value| value.parse::<IpAddr>().ok())
        .map(|ip| json!(ip.to_string()))
        .collect()
}

/// `interfaces.{lan,wan4,wan6}` in the ubus `network.interface.*` shape the
/// ZWRT collector emits (`up`, `proto`, `device`, `ipv4[]`, `ipv6[]`, `dns[]`).
pub async fn interfaces(cfg: &BTreeMap<String, String>) -> Value {
    let lan_dev = "bridge0";
    let wan4_dev = cfg
        .get("wan_v4_dev_name")
        .map_or("rmnet_data0", String::as_str);
    let wan6_dev = cfg.get("wan_v6_dev_name").map_or(wan4_dev, String::as_str);
    let addresses = address_dump().await;
    let lan4 = addresses_for(&addresses, lan_dev, true);
    let wan4 = addresses_for(&addresses, wan4_dev, true);
    let wan6 = addresses_for(&addresses, wan6_dev, false);
    let iface = |dev: &str, proto: &str, ipv4: Vec<Value>, ipv6: Vec<Value>, dns: Vec<Value>| {
        json!({
            "up": iface_up(dev) && (!ipv4.is_empty() || !ipv6.is_empty()),
            "proto": proto,
            "device": dev,
            "ipv4": ipv4,
            "ipv6": ipv6,
            "dns": dns
        })
    };
    json!({
        "lan": iface(lan_dev, "static", lan4, Vec::new(), dns_list(cfg, &["lan_ipaddr"])),
        "wan4": iface(wan4_dev, "cellular", wan4, Vec::new(),
            dns_list(cfg, &["prefer_dns_auto", "standby_dns_auto"])),
        "wan6": iface(wan6_dev, "cellular", Vec::new(), wan6,
            dns_list(cfg, &["ipv6_prefer_dns_auto", "ipv6_standby_dns_auto"])),
    })
}

fn valid_mac(value: &str) -> bool {
    value.len() == 17
        && value.split(':').count() == 6
        && value
            .split(':')
            .all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// dnsmasq lease file lines are `expiry mac ip hostname client-id`.
fn parse_leases(text: &str) -> BTreeMap<String, (String, String)> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 4 || !valid_mac(fields[1]) || fields[2].parse::<IpAddr>().is_err() {
            continue;
        }
        let name = if fields[3] == "*" { "" } else { fields[3] };
        out.insert(
            fields[1].to_ascii_lowercase(),
            (
                fields[2].to_owned(),
                name.chars().filter(|c| !c.is_control()).take(64).collect(),
            ),
        );
    }
    out
}

/// `iw dev X station dump` header lines: `Station <mac> (on <dev>)`.
fn parse_stations(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.strip_prefix("Station "))
        .filter_map(|rest| rest.split_whitespace().next())
        .filter(|mac| valid_mac(mac))
        .map(str::to_ascii_lowercase)
        .collect()
}

/// `/proc/net/arp` rows for completed neighbours on one device.
fn parse_arp(text: &str, dev: &str) -> Vec<(String, String)> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            (f.len() >= 6 && f[2] == "0x2" && f[5] == dev && valid_mac(f[3]))
                .then(|| (f[3].to_ascii_lowercase(), f[0].to_owned()))
        })
        .collect()
}

/// Online clients: Wi-Fi stations from `iw` (the AP's own address is listed as
/// a station by this driver and is skipped), plus wired/USB neighbours that
/// answered ARP while the USB link has carrier. DHCP leases only supply names
/// and addresses; they never decide who is online.
pub async fn clients() -> Option<Value> {
    let own: Vec<String> = ["wlan0", "bridge0"]
        .iter()
        .filter_map(|dev| read(&format!("/sys/class/net/{dev}/address")))
        .map(|mac| mac.to_ascii_lowercase())
        .collect();
    // Never query `/var/run/hostapd/*` from this background 1s sampler: on
    // QCA6490 (`wlan.ko`), hostapd `STA-FIRST`/`STA-NEXT` triggers a ~120 ms
    // kernel busy-wait per station at nice -20.
    let iw = tool("ZWRT_DATAD_U50_IW_BIN", "/usr/sbin/iw");
    let raw = command::run(
        &iw,
        ["dev", "wlan0", "station", "dump"],
        Duration::from_secs(2),
    )
    .await
    .ok()?;
    let wifi: Vec<String> = parse_stations(&String::from_utf8_lossy(&raw))
        .into_iter()
        .filter(|mac| !own.contains(mac))
        .collect();
    let leases = parse_leases(&read("/etc_rw/ztembb/configs/dnsmasq.leases").unwrap_or_default());
    let arp = parse_arp(&read("/proc/net/arp").unwrap_or_default(), "bridge0");
    let usb_link = read_i64("/sys/class/net/rndis0/carrier") == Some(1);
    let lan: Vec<(String, String)> = if usb_link {
        arp.iter()
            .filter(|(mac, _)| !wifi.contains(mac) && !own.contains(mac))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let mut list = Vec::new();
    for (mac, arp_ip) in wifi
        .iter()
        .map(|mac| {
            let ip = arp.iter().find(|(m, _)| m == mac).map(|(_, ip)| ip.clone());
            (mac.clone(), ip.unwrap_or_default())
        })
        .chain(lan.iter().cloned())
    {
        let (ip, name) = leases
            .get(&mac)
            .cloned()
            .unwrap_or_else(|| (arp_ip.clone(), String::new()));
        let ip = if arp_ip.is_empty() { ip } else { arp_ip };
        list.push(json!({"name":name,"ip":ip,"mac":mac}));
        if list.len() == MAX_CLIENTS {
            break;
        }
    }
    let mut out = json!({
        "total": wifi.len() + lan.len(),
        "wifi": wifi.len(),
        "lan": lan.len(),
        "list": list
    });
    crate::client_stats::enrich_clients_block_cached(&mut out);
    Some(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostapdRadioStatus {
    pub state: &'static str, // "dfs" | "starting" | "ready" | "off"
    pub iface: String,
    pub channel: Option<u32>,
    pub freq_mhz: Option<u32>,
    pub cac_seconds: Option<u32>,
    pub remaining_seconds: Option<u32>,
}

fn hostapd_rank(state: &str) -> u8 {
    match state {
        "dfs" => 4,
        "starting" => 3,
        "ready" => 2,
        "off" => 1,
        _ => 0,
    }
}

pub fn parse_hostapd_status(iface: &str, raw: &str) -> Option<HostapdRadioStatus> {
    let mut state: Option<&'static str> = None;
    let mut channel: Option<u32> = None;
    let mut freq_mhz: Option<u32> = None;
    let mut cac_seconds: Option<u32> = None;
    let mut remaining_seconds: Option<u32> = None;
    for line in raw.lines() {
        let Some((k, v)) = line.trim().split_once('=') else {
            continue;
        };
        match k {
            "state" => {
                state = match v {
                    "DFS" => Some("dfs"),
                    "ENABLED" => Some("ready"),
                    "DISABLED" => Some("off"),
                    "UNINITIALIZED" | "COUNTRY_UPDATE" | "HT_SCAN" | "ACS" => Some("starting"),
                    _ => None,
                };
            }
            "channel" => channel = v.parse::<u32>().ok().filter(|&c| c > 0 && c <= 233),
            "freq" => freq_mhz = v.parse::<u32>().ok().filter(|&f| (2400..=7200).contains(&f)),
            "cac_time_seconds" => {
                cac_seconds = v.parse::<u32>().ok().filter(|&s| s <= 1200);
            }
            "cac_time_left_seconds" => {
                remaining_seconds = v.parse::<u32>().ok().filter(|&s| s <= 1200);
            }
            _ => {}
        }
    }
    let mut st = state?;
    if remaining_seconds.is_some_and(|s| s > 0) {
        st = "dfs";
    }
    Some(HostapdRadioStatus {
        state: st,
        iface: iface.to_owned(),
        channel,
        freq_mhz,
        cac_seconds,
        remaining_seconds,
    })
}

#[cfg(unix)]
fn query_hostapd_socket(ctrl_dir: &str, iface: &str) -> Option<String> {
    use std::os::unix::net::UnixDatagram;
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(1);

    let remote = format!("{ctrl_dir}/{iface}");
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let local = format!("/tmp/.zwrt-datad-hpd-{}-{seq}", std::process::id());
    let _ = fs::remove_file(&local);
    let sock = UnixDatagram::bind(&local).ok()?;
    let _ = sock.set_read_timeout(Some(Duration::from_millis(80)));
    let _ = sock.set_write_timeout(Some(Duration::from_millis(80)));
    let res = (|| {
        sock.connect(&remote).ok()?;
        sock.send(b"STATUS").ok()?;
        let mut buf = [0u8; 4096];
        let n = sock.recv(&mut buf).ok()?;
        Some(String::from_utf8_lossy(&buf[..n]).into_owned())
    })();
    let _ = fs::remove_file(&local);
    res
}

/// Probe active hostapd control sockets for DFS CAC / startup progress.
/// Uses the pure in-memory `STATUS` command (never `STA-FIRST`), so it completes
/// in <1 ms without triggering QCA `wlan.ko` station-dump busy-waits.
pub fn hostapd_radio_status() -> Option<HostapdRadioStatus> {
    #[cfg(not(unix))]
    {
        return None;
    }
    #[cfg(unix)]
    {
        let mut best: Option<HostapdRadioStatus> = None;
        for ctrl_dir in ["/var/run/hostapd", "/data/vendor/wifi/hostapd"] {
            let Ok(entries) = fs::read_dir(ctrl_dir) else {
                continue;
            };
            let mut checked = 0usize;
            for entry in entries.flatten() {
                if checked >= 8 {
                    break;
                }
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if !name.starts_with("wlan")
                    || !name[4..].bytes().all(|b| b.is_ascii_digit() || b == b'-')
                    || name.len() <= 4
                {
                    continue;
                }
                checked += 1;
                let Some(raw) = query_hostapd_socket(ctrl_dir, &name) else {
                    continue;
                };
                let Some(parsed) = parse_hostapd_status(&name, &raw) else {
                    continue;
                };
                let replace = match &best {
                    None => true,
                    Some(cur) => {
                        hostapd_rank(parsed.state) > hostapd_rank(cur.state)
                            || (parsed.state == "dfs"
                                && cur.state == "dfs"
                                && parsed.remaining_seconds.unwrap_or(0)
                                    > cur.remaining_seconds.unwrap_or(0))
                    }
                };
                if replace {
                    best = Some(parsed);
                }
            }
            if best.is_some() {
                break;
            }
        }
        best
    }
}

pub fn hostapd_dfs_json(status: &HostapdRadioStatus) -> Value {
    json!({
        "active": status.state == "dfs",
        "state": status.state,
        "iface": status.iface,
        "channel": status.channel,
        "freq_mhz": status.freq_mhz,
        "cac_seconds": status.cac_seconds,
        "remaining_seconds": status.remaining_seconds,
    })
}

pub const MIN_CACHE_HEADROOM_BYTES: u64 = 8 * 1024 * 1024;

#[cfg(unix)]
pub fn path_storage_stats(path: &Path) -> Option<(u64, u64, u8)> {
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
pub fn path_storage_stats(_path: &Path) -> Option<(u64, u64, u8)> {
    None
}

fn check_storage_headroom_with_free(
    free: u64,
    incoming_bytes: u64,
    existing_bytes: u64,
) -> Result<(), String> {
    let effective_free = free.saturating_add(existing_bytes);
    let required = incoming_bytes.saturating_add(MIN_CACHE_HEADROOM_BYTES);
    if effective_free < required {
        return Err(format!(
            "存储空间不足：当前可用 {:.1} MB，本次写入并预留 8 MB 安全余量需 {:.1} MB（防止存储写满触发系统重置），请先清理部分文件后再试",
            effective_free as f64 / (1024.0 * 1024.0),
            required as f64 / (1024.0 * 1024.0)
        ));
    }
    Ok(())
}

/// Ensure writing `incoming_bytes` (replacing `existing_bytes`) leaves at least
/// 8 MiB free on the target filesystem so `/cache` never hits 100% full (which
/// causes `touch /cache/WriteFlag` to fail on boot and wipe `/cache`).
pub fn check_storage_headroom(
    dir: &Path,
    incoming_bytes: u64,
    existing_bytes: u64,
) -> Result<(), String> {
    let Some((free, _, _)) = path_storage_stats(dir) else {
        return Ok(());
    };
    check_storage_headroom_with_free(free, incoming_bytes, existing_bytes)
}

/// On U50 Pro / MU5120 stock firmware, `/etc/initscripts/firmware-ubi-mount.sh`
/// formats the entire `/cache` UBIFS volume on boot if usage exceeds 35% and
/// none of `/cache/delta.bin`, `/cache/delta.package`, or `/cache/update.flg`
/// exists. Maintain a zero-byte `/cache/delta.package` guard whenever:
/// - `data_dir` lives under `/cache/` and the U50 UBI mount script is present,
/// - `dm_auto_download` is forced off (`0`) if enabled so `zte_dm` never treats
///   `delta.package` as an auto-install update on sleep/shutdown (which also
///   keeps OEM OTA auto-updates disabled), and
/// - `/cache/delta.bin` is absent (no active firmware flashing in progress).
/// Never overwrites an existing file (uses `O_CREAT | O_EXCL`).
pub fn ensure_u50_cache_wipe_guard(data_dir: &Path) -> bool {
    ensure_u50_cache_wipe_guard_impl(data_dir, false)
}

/// Boot-time variant that always enforces `dm_auto_download=0` even when
/// `/cache/delta.package` already exists.
pub fn ensure_u50_cache_wipe_guard_on_boot(data_dir: &Path) -> bool {
    ensure_u50_cache_wipe_guard_impl(data_dir, true)
}

fn ensure_u50_cache_wipe_guard_impl(data_dir: &Path, enforce_dm_off: bool) -> bool {
    if !data_dir.starts_with("/cache") {
        return false;
    }
    let cache_root = Path::new("/cache");
    let mount_script = Path::new("/etc/initscripts/firmware-ubi-mount.sh");
    let cfg = tool("ZWRT_DATAD_U50_CFG_BIN", "/usr/bin/cfg");
    ensure_cache_wipe_guard_in(cache_root, mount_script, &cfg, enforce_dm_off)
}

pub fn is_u50_cache_wipe_protected(data_dir: &Path) -> bool {
    if !data_dir.starts_with("/cache") {
        return true;
    }
    let mount_script = Path::new("/etc/initscripts/firmware-ubi-mount.sh");
    if !mount_script.is_file() {
        return true;
    }
    Path::new("/cache/delta.package").is_file() || Path::new("/cache/delta.bin").is_file()
}

fn read_cfg_value_sync(cfg_bin: &str, key: &str) -> Option<String> {
    if !Path::new(cfg_bin).is_file() {
        return None;
    }
    let out = std::process::Command::new(cfg_bin)
        .args(["get", key])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn disable_dm_auto_download_if_enabled(cfg_bin: &str) {
    if read_cfg_value_sync(cfg_bin, "dm_auto_download").as_deref() == Some("1") {
        let _ = std::process::Command::new(cfg_bin)
            .args(["set", "dm_auto_download=0"])
            .status();
    }
}

fn lock_immutable_empty_guard(guard: &Path) {
    let Ok(meta) = fs::metadata(guard) else {
        return;
    };
    if !meta.is_file() || meta.len() != 0 {
        return;
    }
    let chattr = ["/bin/chattr", "/usr/bin/chattr"]
        .into_iter()
        .find(|p| Path::new(p).is_file());
    if let Some(bin) = chattr {
        let _ = std::process::Command::new(bin)
            .args(["+i"])
            .arg(guard)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

fn ensure_cache_wipe_guard_in(
    cache_root: &Path,
    mount_script: &Path,
    cfg_bin: &str,
    enforce_dm_off: bool,
) -> bool {
    if !mount_script.is_file() || !cache_root.is_dir() {
        return false;
    }
    // firmware-ubi-mount.sh:468 also wipes /cache if /cache/restore is missing.
    let restore_dir = cache_root.join("restore");
    if !restore_dir.is_dir() {
        let _ = fs::create_dir_all(&restore_dir);
    }
    let guard = cache_root.join("delta.package");
    if guard.is_file() {
        if enforce_dm_off {
            disable_dm_auto_download_if_enabled(cfg_bin);
            lock_immutable_empty_guard(&guard);
        }
        return true;
    }
    if cache_root.join("delta.bin").is_file() {
        return true;
    }
    disable_dm_auto_download_if_enabled(cfg_bin);
    match OpenOptions::new().write(true).create_new(true).open(&guard) {
        Ok(_) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&guard, fs::Permissions::from_mode(0o644));
            }
            lock_immutable_empty_guard(&guard);
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            lock_immutable_empty_guard(&guard);
            true
        }
        Err(_) => false,
    }
}

/// Conservative runtime kernel memory & socket safety guards for U50 Pro.
///
/// Stock U50 Pro `/etc/initscripts/rcS-zte` sets `vm.panic_on_oom=2`, and stock
/// `/etc/sysctl.d/sysctl.conf` mistakenly writes `net.ipv4.tcp_mem=1048576 1048576 1048576`
/// (1M *pages* = 4 GiB on a 691 MiB device!) plus 1 MiB default per-socket
/// `rmem_default`/`wmem_default` with only 3.3 MiB `vm.min_free_kbytes`.
/// Under concurrent Wi-Fi repeater + proxy stress tests, unbounded kernel socket
/// buffers can exhaust RAM and trigger an instant kernel panic reboot.
///
/// This helper only corrects those broken/unsafe values in `/proc/sys` without
/// touching rootfs or reducing `rmem_max`/`wmem_max` peak throughput limits.
pub fn apply_u50_runtime_stability_guards() {
    if !Path::new("/etc/initscripts/rcS-zte").is_file() {
        return;
    }
    apply_u50_runtime_stability_guards_in(Path::new("/proc/sys"));
    apply_u50_modem_ipc_priority_guards();
    apply_u50_wifi_qdisc_guards();
}

fn apply_u50_runtime_stability_guards_in(proc_sys: &Path) {
    // 1. Disable instant kernel panic on OOM (2 -> 0) so extreme bursts never hard-reboot the SoC.
    let panic_on_oom = proc_sys.join("vm/panic_on_oom");
    if let Ok(raw) = fs::read_to_string(&panic_on_oom)
        && raw.trim() != "0"
    {
        let _ = fs::write(&panic_on_oom, b"0\n");
    }

    // 2. Keep a modest 10 MiB atomic reserve for concurrent AP+STA Wi-Fi DMA/SKB allocations.
    let min_free = proc_sys.join("vm/min_free_kbytes");
    if let Ok(raw) = fs::read_to_string(&min_free)
        && raw.trim().parse::<u64>().is_ok_and(|v| v < 10_240)
    {
        let _ = fs::write(&min_free, b"10240\n");
    }

    // 3. Fix stock 4 GiB `tcp_mem` typo (pages > 65536 = 256 MiB) to 64/85/128 MiB
    //    matching the kernel's own `udp_mem` sizing on 691 MiB RAM.
    let tcp_mem = proc_sys.join("net/ipv4/tcp_mem");
    if let Ok(raw) = fs::read_to_string(&tcp_mem)
        && raw
            .split_whitespace()
            .next()
            .and_then(|t| t.parse::<u64>().ok())
            .is_some_and(|low_pages| low_pages > 65_536)
    {
        let _ = fs::write(&tcp_mem, b"16384 21845 32768\n");
    }

    // 4. Lower default per-socket buffer from 1 MiB to 256 KiB (leaving rmem_max/wmem_max at 1 MiB).
    for rel in ["net/core/rmem_default", "net/core/wmem_default"] {
        let path = proc_sys.join(rel);
        if let Ok(raw) = fs::read_to_string(&path)
            && raw.trim().parse::<u64>().is_ok_and(|v| v > 262_144)
        {
            let _ = fs::write(&path, b"262144\n");
        }
    }

    // 5. Shorten NAPI softirq burst window on single-core CPU0 (20ms -> 2ms, 300 -> 96 pkts,
    //    dev_weight 64 -> 48) so softirq yields earlier to Modem IPC without hurting SFE forwarding.
    let budget_usecs = proc_sys.join("net/core/netdev_budget_usecs");
    if let Ok(raw) = fs::read_to_string(&budget_usecs)
        && raw.trim().parse::<u64>().is_ok_and(|v| v > 2_000)
    {
        let _ = fs::write(&budget_usecs, b"2000\n");
    }
    let budget = proc_sys.join("net/core/netdev_budget");
    if let Ok(raw) = fs::read_to_string(&budget)
        && raw.trim().parse::<u64>().is_ok_and(|v| v > 96)
    {
        let _ = fs::write(&budget, b"96\n");
    }
    let dev_weight = proc_sys.join("net/core/dev_weight");
    if let Ok(raw) = fs::read_to_string(&dev_weight)
        && raw.trim().parse::<u64>().is_ok_and(|v| v > 48)
    {
        let _ = fs::write(&dev_weight, b"48\n");
    }

    // 6. Bound local TCP socket windows & unsent-queue pacing so 60-70 concurrent local proxy
    //    connections cannot hoard 50 MiB of SKBs and lock single-core CPU0 in 90%+ NET_RX softirq.
    //    Direct L3/SFE forwarded repeater traffic does not terminate local TCP sockets and stays at
    //    full 450+ Mbps line rate.
    let tcp_rmem = proc_sys.join("net/ipv4/tcp_rmem");
    if let Ok(raw) = fs::read_to_string(&tcp_rmem)
        && raw
            .split_whitespace()
            .nth(2)
            .and_then(|t| t.parse::<u64>().ok())
            .is_some_and(|max_bytes| max_bytes > 393_216)
    {
        let _ = fs::write(&tcp_rmem, b"4096 87380 393216\n");
    }
    let tcp_wmem = proc_sys.join("net/ipv4/tcp_wmem");
    if let Ok(raw) = fs::read_to_string(&tcp_wmem)
        && raw
            .split_whitespace()
            .nth(2)
            .and_then(|t| t.parse::<u64>().ok())
            .is_some_and(|max_bytes| max_bytes > 393_216)
    {
        let _ = fs::write(&tcp_wmem, b"4096 65536 393216\n");
    }
    let limit_out = proc_sys.join("net/ipv4/tcp_limit_output_bytes");
    if let Ok(raw) = fs::read_to_string(&limit_out)
        && raw.trim().parse::<u64>().is_ok_and(|v| v > 196_608)
    {
        let _ = fs::write(&limit_out, b"196608\n");
    }
    let notsent_lowat = proc_sys.join("net/ipv4/tcp_notsent_lowat");
    if let Ok(raw) = fs::read_to_string(&notsent_lowat)
        && raw.trim().parse::<u64>().is_ok_and(|v| v > 98_304)
    {
        let _ = fs::write(&notsent_lowat, b"98304\n");
    }
}

#[cfg(any(unix, test))]
fn target_modem_ipc_nice(comm: &str) -> Option<i32> {
    match comm {
        "glink_modem" | "qrtr_rx" | "qrtr_ns" => Some(-15),
        // Keep userspace Modem/cellular IPC daemons at -12: strictly above DevUI (-10/-3)
        // so DevUI retains full sleep/Wi-Fi wakeup responsiveness without preempting Modem DS.
        "qrtr-ns" | "netmgrd" | "ipacm" => Some(-12),
        _ if comm.starts_with("QCMAP_Connectio")
            || comm.starts_with("zte_topsw_mdm")
            || comm.starts_with("zte_topsw_data")
            || comm.starts_with("zte_topsw_wan")
            || comm.starts_with("zte_topsw_mc") =>
        {
            Some(-12)
        }
        _ => None,
    }
}

/// Elevate Linux-side Modem GLINK/QRTR/DS IPC threads above `ksoftirqd/0` (nice 0)
/// so sustained Wi-Fi forwarding never starves 5G Modem QMI/DS handshakes.
/// Zero idle overhead: these threads sleep until a Modem IPC event arrives.
#[cfg(unix)]
fn apply_u50_modem_ipc_priority_guards() {
    let Ok(entries) = fs::read_dir("/proc") else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid_str) = name.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let proc_dir = entry.path();
        let Ok(comm_raw) = fs::read_to_string(proc_dir.join("comm")) else {
            continue;
        };
        let Some(target) = target_modem_ipc_nice(comm_raw.trim()) else {
            continue;
        };
        let task_dir = proc_dir.join("task");
        let Ok(tasks) = fs::read_dir(&task_dir) else {
            continue;
        };
        for task in tasks.flatten() {
            let tname = task.file_name();
            let Some(tid) = tname.to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            unsafe {
                let cur = libc::getpriority(libc::PRIO_PROCESS, tid as libc::id_t);
                if cur > target {
                    libc::setpriority(libc::PRIO_PROCESS, tid as libc::id_t, target);
                }
            }
        }
    }
}

#[cfg(not(unix))]
fn apply_u50_modem_ipc_priority_guards() {}

/// Cap stock Wi-Fi TX qdisc bufferbloat on U50 Pro (`wlan0`, `zwrt_sta0`).
///
/// Stock U50 Pro leaves `txqueuelen=3000` and `fq_codel limit 10240p memory_limit 32Mb`
/// across 5 hardware queues per Wi-Fi interface (up to 160 MiB/iface). Under high-rate
/// Wi-Fi repeater stress, a brief airtime or driver stall piles up 30+ MiB of unreclaimable
/// kernel SKBs and traps single-core CPU0 in a 95%+ softirq livelock that starves Modem DS.
/// Capping to `txqueuelen=512` and `fq_codel limit 512 memory_limit 2Mb` keeps >6x BDP
/// headroom for 500 Mbps links while stopping SKB/softirq storms completely.
pub fn apply_u50_wifi_qdisc_guards() {
    if !Path::new("/etc/initscripts/rcS-zte").is_file() {
        return;
    }
    let ip = ["/sbin/ip", "/usr/sbin/ip", "/bin/ip"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .unwrap_or("ip");
    let tc = ["/sbin/tc", "/usr/sbin/tc", "/bin/tc"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .unwrap_or("tc");

    for dev in ["wlan0", "zwrt_sta0"] {
        let net_dir = PathBuf::from(format!("/sys/class/net/{dev}"));
        if !net_dir.is_dir() {
            continue;
        }
        if let Ok(qlen) = fs::read_to_string(net_dir.join("tx_queue_len"))
            && qlen.trim().parse::<u64>().is_ok_and(|v| v > 512)
        {
            let _ = std::process::Command::new(ip)
                .args(["link", "set", "dev", dev, "txqueuelen", "512"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        let already_tuned = std::process::Command::new(tc)
            .args(["qdisc", "show", "dev", dev])
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
            .map(|o| {
                let s = String::from_utf8_lossy(&o.stdout);
                s.contains("qdisc mq 1:") && s.contains("memory_limit 2Mb")
            })
            .unwrap_or(false);
        if already_tuned {
            continue;
        }
        let tx_queues = fs::read_dir(net_dir.join("queues"))
            .ok()
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("tx-")))
                    .count()
            })
            .unwrap_or(0)
            .clamp(1, 16);
        let root_ok = std::process::Command::new(tc)
            .args(["qdisc", "replace", "dev", dev, "root", "handle", "1:", "mq"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !root_ok {
            continue;
        }
        for q in 1..=tx_queues {
            let parent = format!("1:{q}");
            let _ = std::process::Command::new(tc)
                .args([
                    "qdisc",
                    "replace",
                    "dev",
                    dev,
                    "parent",
                    &parent,
                    "fq_codel",
                    "limit",
                    "512",
                    "flows",
                    "1024",
                    "quantum",
                    "1514",
                    "target",
                    "5ms",
                    "interval",
                    "100ms",
                    "memory_limit",
                    "2Mb",
                    "ecn",
                    "drop_batch",
                    "64",
                ])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn battery_fixture(name: &str, values: &[(&str, &str, &str)]) -> Map<String, Value> {
        let dir =
            std::env::temp_dir().join(format!("u50-sys-battery-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (supply, file, value) in values {
            let supply = dir.join(supply);
            fs::create_dir_all(&supply).unwrap();
            fs::write(supply.join(file), format!("{value}\n")).unwrap();
        }
        // Use a local reader so these fixtures cannot race the process-wide
        // ZWRT_DATAD_U50_ROOT override used by the thermal test.
        let out = battery_extra_with(|supply, file| {
            fs::read_to_string(dir.join(supply).join(file))
                .ok()
                .map(|value| value.trim().to_owned())
        });
        let _ = fs::remove_dir_all(dir);
        out
    }

    #[test]
    fn battery_status_preserves_full_unplugged_and_unknown_states() {
        for (status, expected, present) in [
            ("Charging", 1, "1"),
            ("Discharging", 2, "0"),
            ("Not charging", 3, "1"),
            ("Full", 4, "1"),
            ("Unknown", 0, "0"),
        ] {
            let mut battery = battery_fixture(
                "states",
                &[
                    ("battery_zte", "status", status),
                    ("charger_zte", "present", present),
                    ("charger_zte", "type", "Mains"),
                ],
            );
            assert_eq!(battery["charging"], expected, "{status}");
            assert_eq!(battery["status"], status);
            assert_eq!(battery["charger_connect"], present.parse::<i64>().unwrap());
            assert_eq!(battery["charger_type_name"], "Mains");
            assert!(!battery.contains_key("charger_type"));

            // Full/unplugged states must remain usable by power forwarding,
            // whose mainline contract accepts known status values 1..=4.
            battery.insert("percent".into(), json!(100));
            assert_eq!(
                crate::sms_forward::power_state(Some(&Value::Object(battery))),
                (expected > 0).then_some((100, expected))
            );
        }
    }

    #[test]
    fn battery_status_uses_valid_fallback_without_fabricating_a_state() {
        let fallback = battery_fixture(
            "fallback",
            &[
                ("battery_zte", "status", "unsupported"),
                ("battery", "status", "Full"),
            ],
        );
        assert_eq!(fallback["charging"], 4);
        assert_eq!(fallback["status"], "Full");
        let absent = battery_fixture("fallback", &[("battery", "status", "Discharging")]);
        assert_eq!(absent["charging"], 2);
        let unknown = battery_fixture(
            "fallback",
            &[
                ("battery_zte", "status", "Unknown"),
                ("battery", "status", "Charging"),
            ],
        );
        assert_eq!(unknown["charging"], 0);
        let invalid = battery_fixture(
            "fallback",
            &[
                ("battery_zte", "status", "unsupported"),
                ("battery", "status", "invalid"),
            ],
        );
        assert!(!invalid.contains_key("charging"));
        assert_eq!(invalid["status"], "unsupported");
        assert!(battery_fixture("fallback", &[]).is_empty());
    }

    #[test]
    fn charger_presence_validates_flags_and_preserves_explicit_disconnect() {
        let fallback = battery_fixture(
            "presence",
            &[("charger_zte", "present", "9"), ("usb", "present", "1")],
        );
        assert_eq!(fallback["charger_connect"], 1);
        let disconnected = battery_fixture(
            "presence",
            &[("charger_zte", "present", "0"), ("usb", "online", "1")],
        );
        assert_eq!(disconnected["charger_connect"], 0);
        let online = battery_fixture("presence", &[("usb", "online", "1")]);
        assert_eq!(online["charger_connect"], 1);
        let invalid = battery_fixture(
            "presence",
            &[
                ("charger_zte", "present", "-1"),
                ("usb", "present", "2"),
                ("usb", "online", "bad"),
            ],
        );
        assert!(!invalid.contains_key("charger_connect"));
    }

    #[test]
    fn parses_ip_output_and_keeps_only_global_addresses_of_the_family() {
        let v4 = "12: rmnet_data0    inet 10.38.1.22/30 scope global rmnet_data0\\       valid_lft forever\n";
        assert_eq!(
            parse_addresses(v4, true),
            vec![json!({"address":"10.38.1.22","mask":30})]
        );
        let v6 = "12: rmnet_data0    inet6 2408:8418:6380:4f5a::1/64 scope global \\  valid_lft forever\n\
                  12: rmnet_data0    inet6 fe80::1/64 scope link \\  valid_lft forever\n";
        assert_eq!(
            parse_addresses(v6, false),
            vec![json!({"address":"2408:8418:6380:4f5a::1","mask":64})]
        );
        assert!(parse_addresses(v4, false).is_empty());
    }

    #[test]
    fn notification_sample_uses_calibrated_percent_without_reading_current_or_temperature() {
        let sample = power_battery_with(|s, f| match (s, f) {
            ("battery_zte", "capacity_mbb") => Some("33".into()),
            ("battery_zte", "status") => None,
            ("battery", "status") => Some("Discharging".into()),
            _ => panic!("unnecessary read {s}/{f}"),
        })
        .unwrap();
        assert_eq!(
            sample,
            json!({"percent":33,"charging":2,"status":"Discharging"})
        );
        for (raw, valid) in [
            ("0", true),
            ("100", true),
            ("101", false),
            ("-1", false),
            ("bad", false),
        ] {
            let sample = power_battery_with(|_, f| match f {
                "capacity" | "capacity_mbb" => Some(raw.into()),
                "status" => Some("Full".into()),
                _ => panic!("unexpected read"),
            });
            assert_eq!(sample.is_some(), valid);
            if valid {
                assert_eq!(sample.unwrap()["charging"], 4);
            }
        }
        assert!(power_battery_with(|_, _| None).is_none());
        assert!(
            power_battery_with(|_, f| Some(
                if f.contains("capacity") {
                    "33"
                } else {
                    "invalid"
                }
                .into()
            ))
            .is_none()
        );
    }

    #[test]
    fn one_ip_dump_keeps_lan_wan_and_address_families_separate() {
        let dump = "1: lo inet 127.0.0.1/8 scope host lo\n\
            2: bridge0 inet 192.168.0.1/24 scope global bridge0\n\
            3: rmnet_data0@rmnet_ipa0 inet 10.38.1.22/30 scope global rmnet_data0\n\
            4: rmnet_data1 inet6 2408:1::1/64 scope global\n\
            4: rmnet_data1 inet6 fe80::1/64 scope link\n\
            5: rmnet_data01 inet 10.99.1.1/24 scope global\n";
        assert_eq!(
            addresses_for(dump, "bridge0", true),
            vec![json!({"address":"192.168.0.1","mask":24})]
        );
        assert_eq!(
            addresses_for(dump, "rmnet_data0", true),
            vec![json!({"address":"10.38.1.22","mask":30})]
        );
        assert_eq!(
            addresses_for(dump, "rmnet_data1", false),
            vec![json!({"address":"2408:1::1","mask":64})]
        );
        assert!(addresses_for(dump, "rmnet_data0", false).is_empty());
        assert!(addresses_for(dump, "missing", true).is_empty());
        assert!(addresses_for("", "bridge0", true).is_empty());
    }

    #[test]
    fn stations_leases_and_arp_parse_strictly() {
        let dump = "Station b8:d4:bc:b5:48:cf (on wlan0)\n\trx packets:\t0\nStation AA:BB:CC:00:11:22 (on wlan0)\nStation bad (on wlan0)\n";
        assert_eq!(
            parse_stations(dump),
            vec!["b8:d4:bc:b5:48:cf", "aa:bb:cc:00:11:22"]
        );
        let leases = parse_leases(
            "1790785134 aa:bb:cc:00:11:22 192.168.0.195 LAPTOP 01:aa\n1 zz 1.1.1.1 x\n2 aa:bb:cc:00:11:33 192.168.0.9 * *\n",
        );
        assert_eq!(leases["aa:bb:cc:00:11:22"].1, "LAPTOP");
        assert_eq!(leases["aa:bb:cc:00:11:33"].1, "");
        assert_eq!(leases.len(), 2);
        let arp = "IP address       HW type     Flags       HW address            Mask     Device\n\
                   192.168.0.5      0x1         0x2         aa:bb:cc:00:11:44     *        bridge0\n\
                   192.168.0.6      0x1         0x0         aa:bb:cc:00:11:55     *        bridge0\n\
                   10.0.0.1         0x1         0x2         aa:bb:cc:00:11:66     *        rmnet_data0\n";
        assert_eq!(
            parse_arp(arp, "bridge0"),
            vec![("aa:bb:cc:00:11:44".into(), "192.168.0.5".into())]
        );
    }

    #[test]
    fn thermal_selection_drops_unavailable_and_pseudo_zones() {
        let dir = std::env::temp_dir().join(format!("u50-sys-thermal-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (index, (kind, temp)) in [
            ("cpu0-0-usr", "42800"),
            ("cpu0-0-lowf", "43200"),
            ("modem-mmw0-usr", "-273000"),
            ("pm8150b-vbat-lvl0", "4334"),
            ("battery_zte", "3400"),
            ("battery", "34700"),
            // sdxlemur (U50 Pro) pseudo-zones and sensor names.
            ("vbat", "4185"),
            ("socd", "22"),
            ("modem-beamer-usr", "85854"),
            ("cpuss-0-usr", "39900"),
            ("mdmq6-0-usr", "40200"),
        ]
        .into_iter()
        .enumerate()
        {
            let zone = dir.join(format!("sys/class/thermal/thermal_zone{index}"));
            fs::create_dir_all(&zone).unwrap();
            fs::write(zone.join("type"), format!("{kind}\n")).unwrap();
            fs::write(zone.join("temp"), format!("{temp}\n")).unwrap();
        }
        // A zone whose temp cannot be read (EINVAL on the device) is skipped.
        let broken = dir.join("sys/class/thermal/thermal_zone12");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("type"), "soc\n").unwrap();
        // SAFETY: tests in this module are the only users of the variable.
        unsafe { std::env::set_var("ZWRT_DATAD_U50_ROOT", &dir) };
        let zones = thermal_zones();
        assert_eq!(
            zones,
            vec![
                ("cpu0-0-usr".to_owned(), 42800),
                ("battery".to_owned(), 34700),
                ("cpuss-0-usr".to_owned(), 39900),
                ("mdmq6-0-usr".to_owned(), 40200)
            ]
        );
        assert_eq!(cpu_celsius(&zones), Some(43));
        assert_eq!(thermal_block(&zones)["cpu_celsius"], 43);
        // The U50 Pro zone names alone also select a CPU temperature.
        assert_eq!(cpu_celsius(&[("cpuss-0-usr".to_owned(), 39900)]), Some(40));
        assert_eq!(cpu_celsius(&[("mdmq6-0-usr".to_owned(), 40200)]), Some(40));
        assert_eq!(cpu_celsius(&[("mdmss-0-usr".to_owned(), 40200)]), None);
        unsafe { std::env::remove_var("ZWRT_DATAD_U50_ROOT") };
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn usb_current_uses_the_measured_node_and_preserves_real_zero() {
        for value in ["502810", "0"] {
            let extra = battery_fixture(
                "usb-current-primary",
                &[
                    ("usb", "current_now", value),
                    ("usb", "input_current_now", "900000"),
                    ("usb", "online", "0"),
                    ("battery", "current_now", "249633"),
                ],
            );
            assert_eq!(extra["chg_ua"], value.parse::<i64>().unwrap());
        }
    }

    #[test]
    fn usb_current_fallback_never_fabricates_a_missing_measurement() {
        for primary in [
            None,
            Some("unavailable"),
            Some("-1"),
            Some("9223372036854775808"),
        ] {
            let mut values = vec![("usb", "input_current_now", "456000")];
            if let Some(primary) = primary {
                values.push(("usb", "current_now", primary));
            }
            let extra = battery_fixture("usb-current-fallback", &values);
            assert_eq!(extra["chg_ua"], 456000);
        }
        for values in [
            vec![],
            vec![("battery", "current_now", "502810")],
            vec![
                ("usb", "current_now", "bad"),
                ("usb", "input_current_now", "-1"),
            ],
        ] {
            assert!(!battery_fixture("usb-current-unknown", &values).contains_key("chg_ua"));
        }
    }

    #[test]
    fn battery_sign_and_capacity_follow_the_recognized_state() {
        // sdxlemur (U50 Pro): positive current while charging, capacity from
        // the learned full charge, charger presence from the USB node.
        let extra = battery_fixture(
            "sdxlemur",
            &[
                ("battery", "status", "Charging"),
                ("battery", "current_now", "899353"),
                ("battery", "voltage_now", "4220314"),
                ("battery", "cycle_count", "232"),
                ("battery", "charge_full", "9532000"),
                ("battery", "health", "Good"),
                ("usb", "present", "1"),
                ("usb", "voltage_now", "4460544"),
            ],
        );
        assert_eq!(extra["bat_ua"], json!(899353));
        assert_eq!(extra["capacity_mah"], json!(9532));
        assert_eq!(extra["charger_connect"], json!(1));
        assert_eq!(extra["bat_uv"], json!(4220314));
        assert_eq!(extra["chg_uv"], json!(4460544));
        assert_eq!(extra["health"], json!(1));
        assert_eq!(extra["cycle_count"], json!(232));
        assert_eq!(extra["charging"], json!(1));

        // sdxprairie (U50S): negative current while charging is flipped, both
        // with the status on the `battery` node and on `battery_zte`.
        for (name, status_supply) in [("sdxprairie", "battery"), ("sdxprairie-zte", "battery_zte")]
        {
            let extra = battery_fixture(
                name,
                &[
                    (status_supply, "status", "Charging"),
                    ("battery", "current_now", "-114000"),
                ],
            );
            assert_eq!(extra["bat_ua"], json!(114000), "{name}");
            assert_eq!(extra["charging"], json!(1), "{name}");
        }

        // Discharging keeps the collector convention: negative while draining.
        for raw in ["467000", "-467000"] {
            let extra = battery_fixture(
                "discharging",
                &[
                    ("battery", "status", "Discharging"),
                    ("battery", "current_now", raw),
                ],
            );
            assert_eq!(extra["bat_ua"], json!(-467000));
            assert_eq!(extra["charging"], json!(2));
        }

        // Without a recognized status the raw sign is preserved untouched.
        let extra = battery_fixture("unrecognized", &[("battery", "current_now", "250000")]);
        assert_eq!(extra["bat_ua"], json!(250000));
        assert!(!extra.contains_key("charging"));
    }

    #[test]
    fn os_release_prefers_pretty_name() {
        assert_eq!(
            os_release("ID=\"mdm\"\nNAME=\"mdm\"\nVERSION=\"202607090026\"\n"),
            "mdm 202607090026"
        );
        assert_eq!(os_release("PRETTY_NAME=\"X 1\"\nNAME=x\n"), "X 1");
    }

    #[test]
    fn parses_hostapd_dfs_countdown_and_ready_states() {
        let dfs_raw = "\
state=DFS
freq=5180
channel=36
cac_time_seconds=60
cac_time_left_seconds=37
";
        let dfs = parse_hostapd_status("wlan0", dfs_raw).unwrap();
        assert_eq!(dfs.state, "dfs");
        assert_eq!(dfs.iface, "wlan0");
        assert_eq!(dfs.channel, Some(36));
        assert_eq!(dfs.freq_mhz, Some(5180));
        assert_eq!(dfs.cac_seconds, Some(60));
        assert_eq!(dfs.remaining_seconds, Some(37));

        let ready_raw = "\
state=ENABLED
freq=5180
channel=36
cac_time_seconds=60
cac_time_left_seconds=N/A
";
        let ready = parse_hostapd_status("wlan0", ready_raw).unwrap();
        assert_eq!(ready.state, "ready");
        assert_eq!(ready.remaining_seconds, None);

        let starting = parse_hostapd_status("wlan0", "state=ACS\n").unwrap();
        assert_eq!(starting.state, "starting");
    }

    #[test]
    fn cache_wipe_guard_creates_empty_sentinel_forces_dm_off_and_preserves_existing() {
        let dir = std::env::temp_dir().join(format!(
            "u50-cache-guard-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("cache");
        fs::create_dir_all(&cache).unwrap();
        let script = dir.join("firmware-ubi-mount.sh");
        fs::write(&script, "#!/bin/sh\n").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let state = dir.join("dm.state");
            fs::write(&state, "1\n").unwrap();
            let fake_cfg = dir.join("cfg");
            fs::write(
                &fake_cfg,
                format!(
                    "#!/bin/sh\ncase \"$1:$2\" in\n  get:dm_auto_download) cat '{}' ;;\n  set:dm_auto_download=0) printf '0\\n' > '{}' ;;\nesac\n",
                    state.display(),
                    state.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&fake_cfg, fs::Permissions::from_mode(0o755)).unwrap();

            assert!(ensure_cache_wipe_guard_in(
                &cache,
                &script,
                fake_cfg.to_str().unwrap(),
                true
            ));
            assert_eq!(fs::read_to_string(&state).unwrap().trim(), "0");
            assert!(cache.join("restore").is_dir());
            let guard = cache.join("delta.package");
            assert!(guard.is_file());
            assert_eq!(fs::metadata(&guard).unwrap().len(), 0);

            // Never overwrites an existing non-empty delta.package, but boot check still forces dm_auto_download=0
            fs::write(&guard, b"real-fota").unwrap();
            fs::write(&state, "1\n").unwrap();
            assert!(ensure_cache_wipe_guard_in(
                &cache,
                &script,
                fake_cfg.to_str().unwrap(),
                true
            ));
            assert_eq!(fs::read(&guard).unwrap(), b"real-fota");
            assert_eq!(fs::read_to_string(&state).unwrap().trim(), "0");
        }

        #[cfg(not(unix))]
        {
            assert!(ensure_cache_wipe_guard_in(&cache, &script, "/nonexistent/cfg", true));
            let guard = cache.join("delta.package");
            assert!(guard.is_file());
            assert_eq!(fs::metadata(&guard).unwrap().len(), 0);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn storage_headroom_guard_reserves_8_mib_and_explains_reason() {
        let mib = 1024 * 1024;
        assert!(check_storage_headroom_with_free(12 * mib, 4 * mib, 0).is_ok());
        assert!(check_storage_headroom_with_free(9 * mib, 4 * mib, 3 * mib).is_ok());
        let err = check_storage_headroom_with_free(9 * mib, 2 * mib, 0).unwrap_err();
        assert!(err.contains("预留 8 MB 安全余量"));
        assert!(err.contains("防止存储写满"));
    }

    #[test]
    fn runtime_stability_guards_fix_broken_stock_sysctls_conservatively() {
        let dir = std::env::temp_dir().join(format!(
            "u50-sys-stability-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("vm")).unwrap();
        fs::create_dir_all(dir.join("net/ipv4")).unwrap();
        fs::create_dir_all(dir.join("net/core")).unwrap();

        fs::write(dir.join("vm/panic_on_oom"), "2\n").unwrap();
        fs::write(dir.join("vm/min_free_kbytes"), "3364\n").unwrap();
        fs::write(dir.join("net/ipv4/tcp_mem"), "1048576\t1048576\t1048576\n").unwrap();
        fs::write(dir.join("net/core/rmem_default"), "1048576\n").unwrap();
        fs::write(dir.join("net/core/wmem_default"), "1048576\n").unwrap();
        fs::write(dir.join("net/core/netdev_budget_usecs"), "20000\n").unwrap();
        fs::write(dir.join("net/core/netdev_budget"), "300\n").unwrap();
        fs::write(dir.join("net/core/dev_weight"), "64\n").unwrap();
        fs::write(dir.join("net/ipv4/tcp_rmem"), "4096\t87380\t1048576\n").unwrap();
        fs::write(dir.join("net/ipv4/tcp_wmem"), "4096\t65536\t1048576\n").unwrap();
        fs::write(dir.join("net/ipv4/tcp_limit_output_bytes"), "1048576\n").unwrap();
        fs::write(dir.join("net/ipv4/tcp_notsent_lowat"), "4294967295\n").unwrap();

        apply_u50_runtime_stability_guards_in(&dir);

        assert_eq!(fs::read_to_string(dir.join("vm/panic_on_oom")).unwrap().trim(), "0");
        assert_eq!(fs::read_to_string(dir.join("vm/min_free_kbytes")).unwrap().trim(), "10240");
        assert_eq!(
            fs::read_to_string(dir.join("net/ipv4/tcp_mem")).unwrap().trim(),
            "16384 21845 32768"
        );
        assert_eq!(fs::read_to_string(dir.join("net/core/rmem_default")).unwrap().trim(), "262144");
        assert_eq!(fs::read_to_string(dir.join("net/core/wmem_default")).unwrap().trim(), "262144");
        assert_eq!(
            fs::read_to_string(dir.join("net/core/netdev_budget_usecs")).unwrap().trim(),
            "2000"
        );
        assert_eq!(fs::read_to_string(dir.join("net/core/netdev_budget")).unwrap().trim(), "96");
        assert_eq!(fs::read_to_string(dir.join("net/core/dev_weight")).unwrap().trim(), "48");
        assert_eq!(
            fs::read_to_string(dir.join("net/ipv4/tcp_rmem")).unwrap().trim(),
            "4096 87380 393216"
        );
        assert_eq!(
            fs::read_to_string(dir.join("net/ipv4/tcp_wmem")).unwrap().trim(),
            "4096 65536 393216"
        );
        assert_eq!(
            fs::read_to_string(dir.join("net/ipv4/tcp_limit_output_bytes")).unwrap().trim(),
            "196608"
        );
        assert_eq!(
            fs::read_to_string(dir.join("net/ipv4/tcp_notsent_lowat")).unwrap().trim(),
            "98304"
        );

        // Already-sane custom values are left untouched
        fs::write(dir.join("vm/min_free_kbytes"), "16384\n").unwrap();
        fs::write(dir.join("net/ipv4/tcp_mem"), "12288 16384 24576\n").unwrap();
        fs::write(dir.join("net/core/rmem_default"), "131072\n").unwrap();
        fs::write(dir.join("net/core/netdev_budget_usecs"), "1000\n").unwrap();
        fs::write(dir.join("net/core/netdev_budget"), "64\n").unwrap();
        fs::write(dir.join("net/core/dev_weight"), "32\n").unwrap();
        fs::write(dir.join("net/ipv4/tcp_rmem"), "4096 65536 262144\n").unwrap();
        fs::write(dir.join("net/ipv4/tcp_notsent_lowat"), "65536\n").unwrap();
        apply_u50_runtime_stability_guards_in(&dir);
        assert_eq!(fs::read_to_string(dir.join("vm/min_free_kbytes")).unwrap().trim(), "16384");
        assert_eq!(
            fs::read_to_string(dir.join("net/ipv4/tcp_mem")).unwrap().trim(),
            "12288 16384 24576"
        );
        assert_eq!(fs::read_to_string(dir.join("net/core/rmem_default")).unwrap().trim(), "131072");
        assert_eq!(
            fs::read_to_string(dir.join("net/core/netdev_budget_usecs")).unwrap().trim(),
            "1000"
        );
        assert_eq!(fs::read_to_string(dir.join("net/core/netdev_budget")).unwrap().trim(), "64");
        assert_eq!(fs::read_to_string(dir.join("net/core/dev_weight")).unwrap().trim(), "32");
        assert_eq!(
            fs::read_to_string(dir.join("net/ipv4/tcp_rmem")).unwrap().trim(),
            "4096 65536 262144"
        );
        assert_eq!(
            fs::read_to_string(dir.join("net/ipv4/tcp_notsent_lowat")).unwrap().trim(),
            "65536"
        );

        assert_eq!(target_modem_ipc_nice("glink_modem"), Some(-15));
        assert_eq!(target_modem_ipc_nice("qrtr_rx"), Some(-15));
        assert_eq!(target_modem_ipc_nice("netmgrd"), Some(-12));
        assert_eq!(target_modem_ipc_nice("QCMAP_Connectio"), Some(-12));
        assert_eq!(target_modem_ipc_nice("zte_topsw_data_"), Some(-12));
        assert_eq!(target_modem_ipc_nice("zte_topsw_mdm"), Some(-12));
        assert_eq!(target_modem_ipc_nice("zwrt-devui-u50p"), None);

        let _ = fs::remove_dir_all(&dir);
    }
}
