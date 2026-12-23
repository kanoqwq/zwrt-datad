//! Per-client live traffic and speed accounting without disabling hardware offload.
//!
//! Reads per-station byte/rate counters directly from `/var/run/hostapd/*` over
//! Unix datagram sockets (zero subprocess forks; includes QCA WDI3 hardware-
//! offloaded traffic) and USB tethering counters from `/sys/class/net/rndis0`.
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::net::UnixDatagram,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_STATIONS_PER_IFACE: usize = 64;
const SOCKET_TIMEOUT: Duration = Duration::from_millis(200);
const MIN_SPEED_WINDOW_SECS: f64 = 0.25;
const MAX_SPEED_WINDOW_SECS: f64 = 30.0;
/// On QCA6490 (`wlan.ko`), each `NL80211_CMD_GET_STATION` triggered by
/// `hostapd` `STA-FIRST`/`STA-NEXT` spins in kernel mode for ~90-120 ms per
/// station at `nice -20`. Under heavy Wi-Fi repeater throughput this stall
/// triggers a `wlan0` TX backlog & softirq storm that can starve Modem IPC.
/// Throttle live hostapd polls and skip them completely while `wlan0` is busy.
const WIFI_CACHE_TTL: Duration = Duration::from_millis(5000);
const BAND_CACHE_TTL: Duration = Duration::from_secs(60);
const WLAN_BUSY_BYTES_PER_SEC: u64 = 1024 * 1024; // 1 MiB/s (~8 Mbps)
const CPU_BUSY_PCT: u64 = 75;
const WLAN_RATE_MAX_AGE: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default)]
pub struct StationSample {
    pub mac: String,
    pub iface: String,
    pub band: String,
    /// Client download bytes (AP -> STA, i.e., hostapd `tx_bytes`).
    pub rx_bytes: u64,
    /// Client upload bytes (STA -> AP, i.e., hostapd `rx_bytes`).
    pub tx_bytes: u64,
    pub connected_time: Option<u64>,
    pub inactive_ms: Option<u64>,
    /// Client download link rate in kbps (from hostapd `tx_rate_info`).
    pub rx_bitrate_kbps: Option<u32>,
    /// Client upload link rate in kbps (from hostapd `rx_rate_info`).
    pub tx_bitrate_kbps: Option<u32>,
    /// Valid RSSI in dBm (-120..=-1); omitted when driver reports wrapped/invalid values.
    pub signal: Option<i32>,
}

#[derive(Clone, Copy, Debug)]
struct UsbCounters {
    /// Client download bytes (router -> USB host, i.e., rndis0 `tx_bytes`).
    rx_bytes: u64,
    /// Client upload bytes (USB host -> router, i.e., rndis0 `rx_bytes`).
    tx_bytes: u64,
}

#[derive(Clone, Debug)]
struct MacLedger {
    prev_raw_rx: u64,
    prev_raw_tx: u64,
    total_rx: u64,
    total_tx: u64,
    rx_speed: u64,
    tx_speed: u64,
    last_at: Instant,
    usb_since: Option<Instant>,
}

#[derive(Default)]
struct Tracker {
    by_mac: BTreeMap<String, MacLedger>,
}

impl Tracker {
    fn snapshot(&self, mac: &str) -> Option<(u64, u64, u64, u64)> {
        self.by_mac
            .get(mac)
            .map(|e| (e.total_rx, e.total_tx, e.rx_speed, e.tx_speed))
    }

    fn observe(&mut self, mac: &str, raw_rx: u64, raw_tx: u64, now: Instant, is_usb: bool) -> (u64, u64, u64, u64, Option<u64>) {
        if let Some(entry) = self.by_mac.get_mut(mac) {
            let delta_rx = if raw_rx >= entry.prev_raw_rx {
                raw_rx - entry.prev_raw_rx
            } else {
                raw_rx
            };
            let delta_tx = if raw_tx >= entry.prev_raw_tx {
                raw_tx - entry.prev_raw_tx
            } else {
                raw_tx
            };
            entry.prev_raw_rx = raw_rx;
            entry.prev_raw_tx = raw_tx;
            entry.total_rx = entry.total_rx.saturating_add(delta_rx);
            entry.total_tx = entry.total_tx.saturating_add(delta_tx);

            let elapsed = now.saturating_duration_since(entry.last_at).as_secs_f64();
            if elapsed >= MIN_SPEED_WINDOW_SECS {
                if elapsed <= MAX_SPEED_WINDOW_SECS {
                    entry.rx_speed = (delta_rx as f64 / elapsed).round() as u64;
                    entry.tx_speed = (delta_tx as f64 / elapsed).round() as u64;
                } else {
                    entry.rx_speed = 0;
                    entry.tx_speed = 0;
                }
                entry.last_at = now;
            }
            if is_usb && entry.usb_since.is_none() {
                entry.usb_since = Some(now);
            } else if !is_usb {
                entry.usb_since = None;
            }
            let usb_secs = entry
                .usb_since
                .map(|since| now.saturating_duration_since(since).as_secs());
            (
                entry.total_rx,
                entry.total_tx,
                entry.rx_speed,
                entry.tx_speed,
                usb_secs,
            )
        } else {
            let usb_since = is_usb.then_some(now);
            self.by_mac.insert(
                mac.to_owned(),
                MacLedger {
                    prev_raw_rx: raw_rx,
                    prev_raw_tx: raw_tx,
                    total_rx: raw_rx,
                    total_tx: raw_tx,
                    rx_speed: 0,
                    tx_speed: 0,
                    last_at: now,
                    usb_since,
                },
            );
            (raw_rx, raw_tx, 0, 0, is_usb.then_some(0))
        }
    }
}

#[derive(Default)]
struct WifiCache {
    stations: BTreeMap<String, StationSample>,
    stations_at: Option<Instant>,
    bands: BTreeMap<String, (String, Instant)>,
    /// `(wlan0_tx_bytes = client_dl, wlan0_rx_bytes = client_ul, sample_time)`
    wlan_bytes_sample: Option<(u64, u64, Instant)>,
    wlan_dl_bps: u64,
    wlan_ul_bps: u64,
    wlan_rate_at: Option<Instant>,
    cpu_sample: Option<(u64, u64, Instant)>,
    cpu_busy_pct: u64,
    cpu_rate_at: Option<Instant>,
}

fn counter_delta(prev: u64, curr: u64) -> u64 {
    if curr >= prev {
        curr - prev
    } else if prev <= u32::MAX as u64 && curr <= u32::MAX as u64 {
        // 32-bit kernel netdev statistics wrap every 4 GiB on ARMv7.
        ((u32::MAX as u64) - prev) + 1 + curr
    } else {
        curr
    }
}

impl WifiCache {
    fn observe_wlan_counters(
        &mut self,
        ap_tx_bytes: u64,
        ap_rx_bytes: u64,
        now: Instant,
    ) -> (bool, Option<(u64, u64)>) {
        if let Some((prev_tx, prev_rx, prev_at)) = self.wlan_bytes_sample {
            let dt = now.saturating_duration_since(prev_at).as_secs_f64();
            if dt >= MIN_SPEED_WINDOW_SECS {
                let d_dl = counter_delta(prev_tx, ap_tx_bytes);
                let d_ul = counter_delta(prev_rx, ap_rx_bytes);
                self.wlan_dl_bps = (d_dl as f64 / dt).round() as u64;
                self.wlan_ul_bps = (d_ul as f64 / dt).round() as u64;
                self.wlan_rate_at = Some(now);
                self.wlan_bytes_sample = Some((ap_tx_bytes, ap_rx_bytes, now));
            }
        } else {
            self.wlan_bytes_sample = Some((ap_tx_bytes, ap_rx_bytes, now));
        }
        let fresh = self
            .wlan_rate_at
            .is_some_and(|at| now.saturating_duration_since(at) <= WLAN_RATE_MAX_AGE);
        if fresh {
            let total_bps = self.wlan_dl_bps.saturating_add(self.wlan_ul_bps);
            (
                total_bps >= WLAN_BUSY_BYTES_PER_SEC,
                Some((self.wlan_dl_bps, self.wlan_ul_bps)),
            )
        } else {
            (false, None)
        }
    }

    fn observe_cpu_jiffies(&mut self, total: u64, idle: u64, now: Instant) -> bool {
        if let Some((prev_total, prev_idle, prev_at)) = self.cpu_sample {
            let dt = now.saturating_duration_since(prev_at).as_secs_f64();
            if dt >= MIN_SPEED_WINDOW_SECS {
                let dtot = total.saturating_sub(prev_total);
                let didle = idle.saturating_sub(prev_idle);
                if dtot > 0 {
                    let busy = dtot.saturating_sub(didle);
                    self.cpu_busy_pct = busy.saturating_mul(100) / dtot;
                    self.cpu_rate_at = Some(now);
                }
                self.cpu_sample = Some((total, idle, now));
            }
        } else {
            self.cpu_sample = Some((total, idle, now));
        }
        self.cpu_rate_at
            .is_some_and(|at| now.saturating_duration_since(at) <= WLAN_RATE_MAX_AGE)
            && self.cpu_busy_pct >= CPU_BUSY_PCT
    }
}

fn read_wlan0_counters() -> Option<(u64, u64)> {
    let tx = read_u64("/sys/class/net/wlan0/statistics/tx_bytes")?;
    let rx = read_u64("/sys/class/net/wlan0/statistics/rx_bytes")?;
    Some((tx, rx))
}

fn read_cpu_total_and_idle() -> Option<(u64, u64)> {
    let text = fs::read_to_string(at("/proc/stat")).ok()?;
    let line = text.lines().next()?;
    let mut parts = line.split_whitespace();
    if parts.next()? != "cpu" {
        return None;
    }
    let vals: Vec<u64> = parts.filter_map(|p| p.parse::<u64>().ok()).collect();
    if vals.len() < 4 {
        return None;
    }
    let idle = vals[3].saturating_add(vals.get(4).copied().unwrap_or(0));
    let total = vals.into_iter().fold(0u64, u64::saturating_add);
    Some((total, idle))
}

static TRACKER: OnceLock<Mutex<Tracker>> = OnceLock::new();
static WIFI_CACHE: OnceLock<Mutex<WifiCache>> = OnceLock::new();
static SOCK_SEQ: AtomicU64 = AtomicU64::new(1);

fn tracker() -> &'static Mutex<Tracker> {
    TRACKER.get_or_init(|| Mutex::new(Tracker::default()))
}

fn wifi_cache() -> &'static Mutex<WifiCache> {
    WIFI_CACHE.get_or_init(|| Mutex::new(WifiCache::default()))
}

fn at(path: &str) -> PathBuf {
    let root = std::env::var("ZWRT_DATAD_U50_ROOT").unwrap_or_default();
    PathBuf::from(format!("{}{path}", root.trim_end_matches('/')))
}

fn read_text(path: &str) -> Option<String> {
    fs::read_to_string(at(path))
        .ok()
        .map(|s| s.trim().to_owned())
}

fn read_u64(path: &str) -> Option<u64> {
    read_text(path)?.parse().ok()
}

fn valid_mac(value: &str) -> bool {
    value.len() == 17
        && value.split(':').count() == 6
        && value
            .split(':')
            .all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit()))
}

struct TempSockPath(PathBuf);

impl Drop for TempSockPath {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn hostapd_request(sock: &UnixDatagram, cmd: &str) -> Option<String> {
    sock.send(cmd.as_bytes()).ok()?;
    let mut buf = [0u8; 4096];
    let n = sock.recv(&mut buf).ok()?;
    if n == 0 {
        return None;
    }
    Some(String::from_utf8_lossy(&buf[..n]).into_owned())
}

fn band_from_status(status: &str) -> String {
    for line in status.lines() {
        if let Some(freq) = line
            .strip_prefix("freq=")
            .and_then(|v| v.trim().parse::<u32>().ok())
        {
            if freq >= 4900 {
                return "5G".into();
            }
            if (2400..=2500).contains(&freq) {
                return "2.4G".into();
            }
        }
    }
    String::new()
}

fn parse_rate_kbps(value: &str) -> Option<u32> {
    // hostapd `rx_rate_info` / `tx_rate_info` begins with rate in 100 kbps units.
    let raw = value.split_whitespace().next()?.parse::<u64>().ok()?;
    if raw == 0 {
        return None;
    }
    u32::try_from(raw.saturating_mul(100)).ok()
}

fn parse_sta_reply(text: &str, iface: &str, band: &str) -> Option<StationSample> {
    let mut lines = text.lines();
    let first = lines.next()?.trim();
    if first.is_empty() || first.starts_with("FAIL") || !valid_mac(first) {
        return None;
    }
    let mut sample = StationSample {
        mac: first.to_ascii_lowercase(),
        iface: iface.to_owned(),
        band: band.to_owned(),
        ..Default::default()
    };
    for line in lines {
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let val = val.trim();
        match key {
            // AP tx_bytes = client download; AP rx_bytes = client upload.
            "tx_bytes" => {
                if let Ok(v) = val.parse::<u64>() {
                    sample.rx_bytes = v;
                }
            }
            "rx_bytes" => {
                if let Ok(v) = val.parse::<u64>() {
                    sample.tx_bytes = v;
                }
            }
            "connected_time" => {
                if let Ok(v) = val.parse::<u64>() {
                    sample.connected_time = Some(v);
                }
            }
            "inactive_msec" => {
                if let Ok(v) = val.parse::<u64>() {
                    sample.inactive_ms = Some(v);
                }
            }
            "tx_rate_info" => sample.rx_bitrate_kbps = parse_rate_kbps(val),
            "rx_rate_info" => sample.tx_bitrate_kbps = parse_rate_kbps(val),
            "signal" => {
                // QCA wlan.ko reports bogus unsigned values near 120..145 that
                // wrap around i8 into -128..-111; real associated Wi-Fi RSSI
                // sits within -100..-10 dBm.
                if let Ok(v) = val.parse::<i32>()
                    && (-100..=-10).contains(&v)
                {
                    sample.signal = Some(v);
                }
            }
            _ => {}
        }
    }
    Some(sample)
}

fn query_hostapd_socket(sock_path: &Path, iface: &str) -> Vec<StationSample> {
    let seq = SOCK_SEQ.fetch_add(1, Ordering::Relaxed);
    let local = TempSockPath(PathBuf::from(format!(
        "/tmp/.zwrt-hapd-{}-{seq}.sock",
        std::process::id()
    )));
    let _ = fs::remove_file(&local.0);
    let Ok(sock) = UnixDatagram::bind(&local.0) else {
        return Vec::new();
    };
    let _ = sock.set_read_timeout(Some(SOCKET_TIMEOUT));
    let _ = sock.set_write_timeout(Some(SOCKET_TIMEOUT));
    if sock.connect(sock_path).is_err() {
        return Vec::new();
    }

    let now = Instant::now();
    let cached_band = wifi_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .bands
        .get(iface)
        .filter(|(_, at)| now.saturating_duration_since(*at) < BAND_CACHE_TTL)
        .map(|(b, _)| b.clone());
    let band = match cached_band {
        Some(b) => b,
        None => {
            let b = hostapd_request(&sock, "STATUS")
                .map(|s| band_from_status(&s))
                .unwrap_or_default();
            if !b.is_empty() {
                wifi_cache()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .bands
                    .insert(iface.to_owned(), (b.clone(), now));
            }
            b
        }
    };

    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut cmd = "STA-FIRST".to_owned();
    for _ in 0..MAX_STATIONS_PER_IFACE {
        let Some(reply) = hostapd_request(&sock, &cmd) else {
            break;
        };
        let Some(sta) = parse_sta_reply(&reply, iface, &band) else {
            break;
        };
        if !seen.insert(sta.mac.clone()) {
            break;
        }
        cmd = format!("STA-NEXT {}", sta.mac);
        out.push(sta);
    }
    out
}

/// Read all live Wi-Fi station stats across every active `/var/run/hostapd/*` socket.
pub fn read_wifi_stations() -> BTreeMap<String, StationSample> {
    let mut map = BTreeMap::new();
    let dir = at("/var/run/hostapd");
    let Ok(entries) = fs::read_dir(dir) else {
        return map;
    };
    let mut names: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if name.starts_with('.') {
                return None;
            }
            Some((name, e.path()))
        })
        .collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    for (iface, path) in names {
        for sta in query_hostapd_socket(&path, &iface) {
            map.insert(sta.mac.clone(), sta);
        }
    }
    map
}

/// Read Wi-Fi station stats, returning `(stations, refreshed_now)`.
/// When `allow_poll` is `false`, returns the cached map without touching any
/// hostapd socket (0 ms). When `allow_poll` is `true`, polls `/var/run/hostapd/*`
/// at most once per `WIFI_CACHE_TTL`, and skips polling completely while `wlan0`
/// is carrying heavy throughput (`>= WLAN_BUSY_BYTES_PER_SEC`) so QCA `wlan.ko`
/// never stalls the datapath at `nice -20`.
fn read_wifi_stations_cached(
    allow_poll: bool,
) -> (BTreeMap<String, StationSample>, bool, Option<(u64, u64)>) {
    let now = Instant::now();
    let wlan_counters = read_wlan0_counters();
    let cpu_jiffies = read_cpu_total_and_idle();
    let live_wlan_speeds;
    {
        let mut guard = wifi_cache().lock().unwrap_or_else(|e| e.into_inner());
        let (wlan_busy, speeds) = wlan_counters
            .map(|(tx, rx)| guard.observe_wlan_counters(tx, rx, now))
            .unwrap_or((false, None));
        live_wlan_speeds = speeds;
        let cpu_busy = cpu_jiffies
            .map(|(total, idle)| guard.observe_cpu_jiffies(total, idle, now))
            .unwrap_or(false);
        if !allow_poll
            || wlan_busy
            || cpu_busy
            || guard
                .stations_at
                .is_some_and(|at| now.saturating_duration_since(at) < WIFI_CACHE_TTL)
        {
            return (guard.stations.clone(), false, live_wlan_speeds);
        }
    }
    let fresh = read_wifi_stations();
    let mut guard = wifi_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.stations = fresh.clone();
    guard.stations_at = Some(Instant::now());
    (fresh, true, live_wlan_speeds)
}

fn read_usb_counters() -> Option<UsbCounters> {
    if read_u64("/sys/class/net/rndis0/carrier") != Some(1) {
        return None;
    }
    // Router rndis0 tx_bytes = USB client download; rx_bytes = USB client upload.
    let rx_bytes = read_u64("/sys/class/net/rndis0/statistics/tx_bytes")?;
    let tx_bytes = read_u64("/sys/class/net/rndis0/statistics/rx_bytes")?;
    Some(UsbCounters { rx_bytes, tx_bytes })
}

fn is_usb_candidate(item: &Value, wifi: &BTreeMap<String, StationSample>, mac: &str) -> bool {
    match item.get("conn").and_then(Value::as_str) {
        Some("usb") => true,
        Some("wifi") => false,
        _ => !wifi.contains_key(mac),
    }
}

fn apply_metrics(
    list: &mut [Value],
    wifi: &BTreeMap<String, StationSample>,
    wifi_fresh: bool,
    wlan_live_speeds: Option<(u64, u64)>,
    usb: Option<UsbCounters>,
    tracker: &mut Tracker,
    now: Instant,
) {
    let wired_count = list
        .iter()
        .filter(|item| {
            item.get("mac")
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase)
                .is_some_and(|mac| is_usb_candidate(item, wifi, &mac))
        })
        .count();
    let wifi_count = list
        .iter()
        .filter(|item| {
            item.get("mac")
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase)
                .is_some_and(|mac| !is_usb_candidate(item, wifi, &mac))
        })
        .count();
    // When hostapd STA-FIRST is skipped during high throughput / high CPU, fall back
    // to zero-cost `/sys/class/net/wlan0/statistics` live speed if there is a single
    // Wi-Fi client (same attribution rule as single-client USB RNDIS below).
    let single_wifi_live = (!wifi_fresh && wifi_count == 1)
        .then_some(wlan_live_speeds)
        .flatten();

    for item in list.iter_mut() {
        let Some(obj) = item.as_object_mut() else {
            continue;
        };
        let Some(mac) = obj
            .get("mac")
            .and_then(Value::as_str)
            .map(str::to_ascii_lowercase)
            .filter(|m| valid_mac(m))
        else {
            continue;
        };

        if let Some(sta) = wifi.get(&mac) {
            let (total_rx, total_tx, mut rx_speed, mut tx_speed) = if wifi_fresh {
                let (rx, tx, rxs, txs, _) =
                    tracker.observe(&mac, sta.rx_bytes, sta.tx_bytes, now, false);
                (rx, tx, rxs, txs)
            } else if let Some(snap) = tracker.snapshot(&mac) {
                snap
            } else {
                (sta.rx_bytes, sta.tx_bytes, 0, 0)
            };
            if let Some((dl_bps, ul_bps)) = single_wifi_live {
                rx_speed = dl_bps;
                tx_speed = ul_bps;
            }
            insert_common(obj, "wifi", &sta.iface, &sta.band, total_rx, total_tx, rx_speed, tx_speed);
            if let Some(secs) = sta.connected_time {
                obj.insert("connected_time".into(), json!(secs));
            }
            if let Some(ms) = sta.inactive_ms {
                obj.insert("inactive_ms".into(), json!(ms));
            }
            if let Some(kbps) = sta.rx_bitrate_kbps {
                obj.insert("rx_bitrate_kbps".into(), json!(kbps));
            }
            if let Some(kbps) = sta.tx_bitrate_kbps {
                obj.insert("tx_bitrate_kbps".into(), json!(kbps));
            }
            if let Some(dbm) = sta.signal {
                obj.insert("signal".into(), json!(dbm));
            }
        } else if obj.get("conn").and_then(Value::as_str) == Some("wifi") {
            if let Some((dl_bps, ul_bps)) = single_wifi_live {
                let (total_rx, total_tx) = tracker
                    .snapshot(&mac)
                    .map(|(rx, tx, _, _)| (rx, tx))
                    .unwrap_or((0, 0));
                insert_common(obj, "wifi", "wlan0", "", total_rx, total_tx, dl_bps, ul_bps);
            }
        } else if let Some(u) = usb {
            obj.insert("conn".into(), json!("usb"));
            obj.insert("iface".into(), json!("rndis0"));
            obj.insert("band".into(), json!("USB"));
            // Only attribute whole-interface rndis0 bytes when there is a single wired client.
            if wired_count == 1 {
                let (total_rx, total_tx, rx_speed, tx_speed, usb_secs) =
                    tracker.observe(&mac, u.rx_bytes, u.tx_bytes, now, true);
                insert_common(obj, "usb", "rndis0", "USB", total_rx, total_tx, rx_speed, tx_speed);
                if let Some(secs) = usb_secs {
                    obj.insert("connected_time".into(), json!(secs));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_common(
    obj: &mut Map<String, Value>,
    conn: &str,
    iface: &str,
    band: &str,
    rx_bytes: u64,
    tx_bytes: u64,
    rx_speed: u64,
    tx_speed: u64,
) {
    obj.insert("conn".into(), json!(conn));
    if !iface.is_empty() {
        obj.insert("iface".into(), json!(iface));
    }
    if !band.is_empty() {
        obj.insert("band".into(), json!(band));
    }
    obj.insert("rx_bytes".into(), json!(rx_bytes));
    obj.insert("tx_bytes".into(), json!(tx_bytes));
    obj.insert("rx_speed".into(), json!(rx_speed));
    obj.insert("tx_speed".into(), json!(tx_speed));
    obj.insert("stats_available".into(), json!(true));
}

fn sort_clients_stable(list: &mut [Value]) {
    list.sort_by(|a, b| {
        let key = |v: &Value| {
            let conn = v.get("conn").and_then(Value::as_str).unwrap_or("");
            let band = v.get("band").and_then(Value::as_str).unwrap_or("");
            let wired = matches!(conn, "usb" | "lan") || band == "USB";
            let ip = v
                .get("ip")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<std::net::Ipv4Addr>().ok())
                .map(u32::from)
                .unwrap_or(u32::MAX);
            let mac = v
                .get("mac")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            (wired, ip, mac)
        };
        key(a).cmp(&key(b))
    });
}

fn enrich_impl(clients: &mut Value, allow_wifi_poll: bool) {
    let Some(list) = clients.get_mut("list").and_then(Value::as_array_mut) else {
        return;
    };
    if list.is_empty() {
        return;
    }
    let (wifi, wifi_fresh, wlan_live_speeds) = read_wifi_stations_cached(allow_wifi_poll);
    let usb = read_usb_counters();
    if !wifi.is_empty() || usb.is_some() || wlan_live_speeds.is_some() {
        let mut guard = tracker().lock().unwrap_or_else(|e| e.into_inner());
        apply_metrics(
            list,
            &wifi,
            wifi_fresh,
            wlan_live_speeds,
            usb,
            &mut guard,
            Instant::now(),
        );
    }
    sort_clients_stable(list);
}

/// Enrich a `clients` JSON object (`{list: [...]}`) on demand (e.g. from
/// `client.access`). Polls `/var/run/hostapd/*` at most once per `WIFI_CACHE_TTL`
/// and reads USB RNDIS sysfs counters directly.
pub fn enrich_clients_block(clients: &mut Value) {
    enrich_impl(clients, true);
}

/// Passive zero-socket enrichment for background `/state` ticks: never opens a
/// hostapd socket (avoiding QCA `wlan.ko` kernel WMI busy-waits), while still
/// keeping cached Wi-Fi stats and live USB RNDIS counters attached.
pub fn enrich_clients_block_cached(clients: &mut Value) {
    enrich_impl(clients, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hostapd_sta_and_maps_ap_tx_to_client_download() {
        let reply = "\
3e:dd:93:89:92:27
flags=[AUTH][ASSOC][AUTHORIZED]
rx_packets=12392
tx_packets=47105
rx_bytes=4903287
tx_bytes=175704269
inactive_msec=650
signal=122
rx_rate_info=150 vhtmcs 0 vhtnss 1 shortGI
tx_rate_info=8667 vhtmcs 9 vhtnss 2 shortGI
connected_time=34
";
        let sta = parse_sta_reply(reply, "wlan0", "5G").unwrap();
        assert_eq!(sta.mac, "3e:dd:93:89:92:27");
        assert_eq!(sta.rx_bytes, 175_704_269); // AP tx -> client download
        assert_eq!(sta.tx_bytes, 4_903_287); // AP rx -> client upload
        assert_eq!(sta.rx_bitrate_kbps, Some(866_700));
        assert_eq!(sta.tx_bitrate_kbps, Some(15_000));
        assert_eq!(sta.connected_time, Some(34));
        assert_eq!(sta.inactive_ms, Some(650));
        assert_eq!(sta.signal, None); // wrapped QCA positive value rejected

        let neg_sig = "aa:bb:cc:dd:ee:ff\nsignal=-54\n";
        assert_eq!(parse_sta_reply(neg_sig, "wlan0", "2.4G").unwrap().signal, Some(-54));

        let wrapped_neg_sig = "aa:bb:cc:dd:ee:ff\nsignal=-117\n";
        assert_eq!(parse_sta_reply(wrapped_neg_sig, "wlan0", "5G").unwrap().signal, None);
    }

    #[test]
    fn tracker_computes_speeds_and_survives_counter_reset() {
        let mut t = Tracker::default();
        let t0 = Instant::now();
        let (rx0, tx0, rxs0, txs0, _) = t.observe("aa:bb:cc:dd:ee:ff", 1000, 500, t0, false);
        assert_eq!((rx0, tx0, rxs0, txs0), (1000, 500, 0, 0));

        // 2 seconds later: +2000 B DL, +400 B UL => 1000 B/s DL, 200 B/s UL.
        let t1 = t0 + Duration::from_secs(2);
        let (rx1, tx1, rxs1, txs1, _) = t.observe("aa:bb:cc:dd:ee:ff", 3000, 900, t1, false);
        assert_eq!((rx1, tx1, rxs1, txs1), (3000, 900, 1000, 200));

        // Back-to-back call 50ms later preserves previous speed instead of flickering to 0.
        let t1b = t1 + Duration::from_millis(50);
        let (_, _, rxs1b, txs1b, _) = t.observe("aa:bb:cc:dd:ee:ff", 3000, 900, t1b, false);
        assert_eq!((rxs1b, txs1b), (1000, 200));

        // Reconnect reset: raw drops from 3000 -> 600 after 2s => total = 3600, speed = 300 B/s.
        let t2 = t1 + Duration::from_secs(2);
        let (rx2, tx2, rxs2, txs2, _) = t.observe("aa:bb:cc:dd:ee:ff", 600, 200, t2, false);
        assert_eq!((rx2, tx2, rxs2, txs2), (3600, 1100, 300, 100));
    }

    #[test]
    fn apply_metrics_handles_wifi_and_single_usb_client() {
        let mut list = vec![
            json!({"name": "Phone", "ip": "192.168.0.180", "mac": "3e:dd:93:89:92:27"}),
            json!({"name": "PC", "ip": "192.168.0.252", "mac": "b8:d4:bc:0c:35:23"}),
        ];
        let mut wifi = BTreeMap::new();
        wifi.insert(
            "3e:dd:93:89:92:27".into(),
            StationSample {
                mac: "3e:dd:93:89:92:27".into(),
                iface: "wlan0".into(),
                band: "5G".into(),
                rx_bytes: 500_000,
                tx_bytes: 50_000,
                connected_time: Some(42),
                inactive_ms: Some(100),
                rx_bitrate_kbps: Some(866_700),
                tx_bitrate_kbps: Some(433_300),
                signal: Some(-48),
            },
        );
        let usb = Some(UsbCounters {
            rx_bytes: 200_000,
            tx_bytes: 20_000,
        });
        let mut trk = Tracker::default();
        let t0 = Instant::now();
        apply_metrics(&mut list, &wifi, true, None, usb, &mut trk, t0);
        assert_eq!(list[0]["conn"], "wifi");
        assert_eq!(list[0]["band"], "5G");
        assert_eq!(list[0]["rx_bytes"], 500_000);
        assert_eq!(list[0]["stats_available"], true);
        assert_eq!(list[1]["conn"], "usb");
        assert_eq!(list[1]["band"], "USB");
        assert_eq!(list[1]["rx_bytes"], 200_000);
        assert_eq!(list[1]["stats_available"], true);

        // Cold Wi-Fi cache without live sysfs speeds must not misclassify an explicitly tagged Wi-Fi client as USB.
        let mut cold = vec![
            json!({"name": "Phone", "ip": "192.168.0.180", "mac": "3e:dd:93:89:92:27", "conn": "wifi"}),
            json!({"name": "PC", "ip": "192.168.0.252", "mac": "b8:d4:bc:0c:35:23", "conn": "usb"}),
        ];
        apply_metrics(&mut cold, &BTreeMap::new(), false, None, usb, &mut trk, t0);
        assert_eq!(cold[0]["conn"], "wifi");
        assert!(cold[0].get("stats_available").is_none());
        assert_eq!(cold[1]["conn"], "usb");
        assert_eq!(cold[1]["stats_available"], true);

        // Single Wi-Fi client during busy skip gets live wlan0 sysfs speed without hostapd STA-FIRST.
        let mut busy_single = vec![
            json!({"name": "Phone", "ip": "192.168.0.180", "mac": "3e:dd:93:89:92:27", "conn": "wifi"}),
            json!({"name": "PC", "ip": "192.168.0.252", "mac": "b8:d4:bc:0c:35:23", "conn": "usb"}),
        ];
        apply_metrics(
            &mut busy_single,
            &wifi,
            false,
            Some((9_500_000, 350_000)),
            usb,
            &mut trk,
            t0,
        );
        assert_eq!(busy_single[0]["rx_speed"], 9_500_000);
        assert_eq!(busy_single[0]["tx_speed"], 350_000);
        assert_eq!(busy_single[0]["stats_available"], true);
    }

    #[test]
    fn wifi_cache_detects_heavy_wlan_throughput_and_recovers_when_idle() {
        let mut cache = WifiCache::default();
        let t0 = Instant::now();
        // First sample seeds baseline without reporting busy.
        assert_eq!(cache.observe_wlan_counters(1_000_000, 100_000, t0), (false, None));
        // 1s later: +500 KiB/s DL, +50 KiB/s UL -> below 1 MiB/s threshold.
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(
            cache.observe_wlan_counters(1_500_000, 150_000, t1),
            (false, Some((500_000, 50_000)))
        );
        // 1s later: +2 MiB/s DL -> busy, must suppress blocking hostapd STA-FIRST.
        let t2 = t1 + Duration::from_secs(1);
        assert_eq!(
            cache.observe_wlan_counters(3_600_000, 250_000, t2),
            (true, Some((2_100_000, 100_000)))
        );
        // 100ms later (within MIN_SPEED_WINDOW_SECS): stays busy from fresh rate.
        let t2b = t2 + Duration::from_millis(100);
        assert_eq!(
            cache.observe_wlan_counters(3_800_000, 260_000, t2b),
            (true, Some((2_100_000, 100_000)))
        );
        // 1s later: +500 KiB/s -> idle again, polling resumes.
        let t3 = t2 + Duration::from_secs(1);
        assert_eq!(
            cache.observe_wlan_counters(4_100_000, 300_000, t3),
            (false, Some((500_000, 50_000)))
        );
        // 32-bit netdev counter wrap (4 GiB boundary) computes accurate delta.
        assert_eq!(counter_delta(u32::MAX as u64 - 999, 1000), 2000);

        // CPU busy guard suppresses STA-FIRST when single-core CPU >= 75% even at low wlan0 rate.
        assert!(!cache.observe_cpu_jiffies(1000, 500, t0));
        assert!(!cache.observe_cpu_jiffies(1100, 560, t1)); // 40% busy -> idle
        assert!(cache.observe_cpu_jiffies(1200, 570, t2)); // 90% busy -> suppress
        assert!(!cache.observe_cpu_jiffies(1300, 650, t3)); // 20% busy -> resume
    }
}
