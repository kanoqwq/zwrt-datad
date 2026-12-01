//! Local battery monitoring and 10-day per-minute battery curve history.
//! Reads read-only `/sys/class/power_supply/*` nodes directly in Rust (zero
//! subprocesses, zero charger/NV writes) to preserve idle power budgets.
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const RANGES: &[&str] = &["full", "charge", "24h", "7d"];

const STEP_SECONDS: i64 = 60;
const KEEP_SECONDS: i64 = 10 * 86_400;
const FULL_PCT: i32 = 95;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_RECORDS: usize = 16_000;
const MIN_CLOCK_SECONDS: i64 = 1_704_067_200; // 2024-01-01 UTC
const FLUSH_BATCH_MINUTES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeState {
    Discharging, // 'D'
    Charging,    // 'C'
    Full,        // 'F'
    Plugged,     // 'P' (connected, not charging)
}

impl ChargeState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Discharging => "D",
            Self::Charging => "C",
            Self::Full => "F",
            Self::Plugged => "P",
        }
    }

    fn from_byte(b: u8) -> Option<Self> {
        match b {
            b'D' => Some(Self::Discharging),
            b'C' => Some(Self::Charging),
            b'F' => Some(Self::Full),
            b'P' => Some(Self::Plugged),
            _ => None,
        }
    }

    fn rank(self) -> u8 {
        match self {
            Self::Charging => 4,
            Self::Full => 3,
            Self::Plugged => 2,
            Self::Discharging => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub t: i64,
    pub pct: i32,
    pub ma: i32,
    pub mw: i32,
    pub mv: i32,
    pub st: ChargeState,
    pub temp_dc: i32, // tenths of degC, e.g. 286 = 28.6 C
}

#[derive(Clone, Debug, Default)]
pub struct LiveSnapshot {
    pub present: bool,
    pub t: i64,
    pub pct: Option<i32>,
    pub raw_pct: Option<i32>,
    pub ma: Option<f64>,
    pub mv: Option<f64>,
    pub mw: Option<f64>,
    pub st: Option<ChargeState>,
    pub online: bool,
    pub temp_dc: Option<i32>,
    pub chg_mv: Option<f64>,
    pub chg_ma: Option<f64>,
    pub cycle_count: Option<i64>,
    pub charge_full_mah: Option<i64>,
    pub charge_design_mah: Option<i64>,
    pub health_text: Option<String>,
    pub charge_type: Option<String>,
    pub charger_type: Option<String>,
}

impl LiveSnapshot {
    fn to_json(&self) -> Value {
        json!({
            "t": self.t,
            "pct": self.pct,
            "raw_pct": self.raw_pct,
            "ma": self.ma,
            "mv": self.mv,
            "mw": self.mw,
            "st": self.st.map(ChargeState::as_str),
            "online": self.online,
            "temp": self.temp_dc,
            "chg_mv": self.chg_mv,
            "chg_ma": self.chg_ma,
            "cycle_count": self.cycle_count,
            "charge_full_mah": self.charge_full_mah,
            "charge_design_mah": self.charge_design_mah,
            "health_text": self.health_text,
            "charge_type": self.charge_type,
            "charger_type": self.charger_type,
        })
    }
}

#[derive(Default)]
struct MinuteAccumulator {
    minute: i64,
    samples: i64,
    sum_ua: i128,
    sum_uv: i128,
    sum_mw: i128,
    pct: i32,
    st: Option<ChargeState>,
    temp_dc: i32,
}

pub struct BatteryHistory {
    path: PathBuf,
    records: Vec<Record>,
    pending_lines: Vec<String>,
    acc: Option<MinuteAccumulator>,
    last_trimmed: i64,
    last_persisted_st: Option<ChargeState>,
}

fn power_supply_root() -> PathBuf {
    std::env::var_os("ZWRT_DATAD_POWER_SUPPLY_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/sys/class/power_supply"))
}

fn read_sysfs_text(root: &Path, supply: &str, file: &str) -> Option<String> {
    let raw = fs::read_to_string(root.join(supply).join(file)).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn read_sysfs_i64(root: &Path, supply: &str, file: &str) -> Option<i64> {
    read_sysfs_text(root, supply, file)?.parse::<i64>().ok()
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

fn normalize_current_ua(raw: i64, status: Option<&str>) -> i64 {
    // Sign convention matching zwrt-datad & e5-linux: positive while charging,
    // negative while discharging.
    match status.map(str::trim) {
        Some("Charging") => raw.abs(),
        Some("Discharging") => -raw.abs(),
        _ => raw,
    }
}

pub fn read_live_from_root(root: &Path, now: i64) -> LiveSnapshot {
    let ps_text = |s: &str, f: &str| read_sysfs_text(root, s, f);
    let ps_i64 = |s: &str, f: &str| read_sysfs_i64(root, s, f);

    let has_battery = ps_text("battery", "type").as_deref() == Some("Battery")
        && ps_text("battery", "present").as_deref() != Some("0")
        || ps_text("battery_zte", "type").as_deref() == Some("Battery")
            && ps_text("battery_zte", "online_mbb").as_deref() != Some("0");

    if !has_battery {
        return LiveSnapshot {
            present: false,
            t: now,
            ..Default::default()
        };
    }

    let raw_pct = ps_i64("battery", "capacity")
        .filter(|v| (0..=100).contains(v))
        .map(|v| v as i32);
    // Prefer OEM calibrated capacity_mbb when valid (matching u50_sys & DevUI).
    let pct = ps_i64("battery_zte", "capacity_mbb")
        .filter(|v| (0..=100).contains(v))
        .map(|v| v as i32)
        .or(raw_pct);

    let status_text = ps_text("battery_zte", "status").or_else(|| ps_text("battery", "status"));
    let mut online = [
        ("charger_zte", "present"),
        ("usb", "present"),
        ("usb", "online"),
        ("dc", "online"),
        ("ac", "online"),
    ]
    .iter()
    .any(|(s, f)| ps_i64(s, f) == Some(1));
    if matches!(status_text.as_deref(), Some("Charging" | "Full")) {
        online = true;
    }

    let st = if !online {
        ChargeState::Discharging
    } else if pct.is_some_and(|p| p >= 100 || (status_text.as_deref() == Some("Full") && p >= FULL_PCT))
    {
        ChargeState::Full
    } else if status_text.as_deref() == Some("Charging") {
        ChargeState::Charging
    } else {
        ChargeState::Plugged
    };

    let uv = ps_i64("battery", "voltage_now")
        .or_else(|| ps_i64("battery_zte", "voltage_now_mbb").map(|mv| mv * 1000));
    let ua = ps_i64("bms", "current_now").or_else(|| {
        let raw = ps_i64("battery", "current_now")?;
        Some(normalize_current_ua(raw, status_text.as_deref()))
    });
    let temp_dc = ps_i64("battery", "temp")
        .filter(|v| (-400..=1200).contains(v))
        .map(|v| v as i32)
        .or_else(|| {
            ps_i64("battery_zte", "temp_mbb")
                .filter(|v| (-40..=120).contains(v))
                .map(|v| (v * 10) as i32)
        });

    let ma = ua.map(|v| (v as f64) / 1000.0);
    let mv = uv.map(|v| (v as f64) / 1000.0);
    let mw = match (ua, uv) {
        (Some(a), Some(v)) => Some(((a as f64) * (v as f64)) / 1_000_000_000.0),
        _ => None,
    };

    let chg_mv = ps_i64("usb", "voltage_now").map(|v| (v as f64) / 1000.0);
    let chg_ma = ps_i64("usb", "current_now")
        .filter(|v| *v >= 0)
        .or_else(|| ps_i64("usb", "input_current_now").filter(|v| *v >= 0))
        .map(|v| (v as f64) / 1000.0);
    let cycle_count = ps_i64("battery", "cycle_count").filter(|v| *v >= 0);
    let charge_full_mah = ps_i64("battery", "charge_full")
        .filter(|v| *v > 0)
        .map(|v| v / 1000);
    let charge_design_mah = ps_i64("battery", "charge_full_design")
        .filter(|v| *v > 0)
        .map(|v| v / 1000);
    let health_text = ps_text("battery_zte", "health").or_else(|| ps_text("battery", "health"));
    let charge_type = ps_text("battery", "charge_type");
    let charger_type = ps_text("usb", "type").or_else(|| ps_text("charger_zte", "type"));

    LiveSnapshot {
        present: true,
        t: now,
        pct,
        raw_pct,
        ma,
        mv,
        mw,
        st: Some(st),
        online,
        temp_dc,
        chg_mv,
        chg_ma,
        cycle_count,
        charge_full_mah,
        charge_design_mah,
        health_text,
        charge_type,
        charger_type,
    }
}

pub fn read_live() -> LiveSnapshot {
    read_live_from_root(&power_supply_root(), unix_now())
}

impl BatteryHistory {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("battery-history.csv");
        let mut records = Vec::new();
        if let Ok(meta) = fs::symlink_metadata(&path)
            && meta.file_type().is_file()
            && meta.len() <= MAX_FILE_BYTES
            && let Ok(text) = fs::read_to_string(&path)
        {
            for line in text.lines() {
                if let Some(rec) = parse_csv_line(line) {
                    if records.last().is_some_and(|last: &Record| rec.t <= last.t) {
                        continue;
                    }
                    records.push(rec);
                }
            }
        }
        if records.len() > MAX_RECORDS {
            let drain = records.len() - MAX_RECORDS;
            records.drain(0..drain);
        }
        let last_persisted_st = records.last().map(|r| r.st);
        let mut this = Self {
            path,
            records,
            pending_lines: Vec::new(),
            acc: None,
            last_trimmed: 0,
            last_persisted_st,
        };
        let now = unix_now();
        if now >= MIN_CLOCK_SECONDS {
            this.trim_old(now);
        }
        this
    }

    pub fn tick_with_snapshot(&mut self, now: i64, live: LiveSnapshot) -> bool {
        if !live.present || now < MIN_CLOCK_SECONDS {
            return false;
        }
        let minute = now - (now % STEP_SECONDS);
        let mut recorded = false;
        if let Some(acc) = self.acc.as_ref()
            && acc.minute != minute
        {
            if acc.samples > 0 {
                let n = acc.samples as i128;
                let rec = Record {
                    t: acc.minute,
                    pct: acc.pct,
                    ma: (acc.sum_ua / n / 1000).clamp(i32::MIN as i128, i32::MAX as i128) as i32,
                    mw: (acc.sum_mw / n).clamp(i32::MIN as i128, i32::MAX as i128) as i32,
                    mv: (acc.sum_uv / n / 1000).clamp(0, i32::MAX as i128) as i32,
                    st: acc.st.unwrap_or(ChargeState::Discharging),
                    temp_dc: acc.temp_dc,
                };
                self.push_record(rec);
                recorded = true;
            }
            self.acc = None;
            self.trim_old(now);
        }

        let (Some(pct), Some(st)) = (live.pct, live.st) else {
            return recorded;
        };
        let ua = live.ma.map(|m| (m * 1000.0).round() as i128).unwrap_or(0);
        let uv = live.mv.map(|m| (m * 1000.0).round() as i128).unwrap_or(0);
        let mw = live.mw.map(|m| m.round() as i128).unwrap_or(0);
        let temp_dc = live.temp_dc.unwrap_or(0);

        let acc = self.acc.get_or_insert_with(|| MinuteAccumulator {
            minute,
            ..Default::default()
        });
        acc.samples += 1;
        acc.sum_ua += ua;
        acc.sum_uv += uv;
        acc.sum_mw += mw;
        acc.pct = pct;
        acc.st = Some(st);
        acc.temp_dc = temp_dc;

        // If this is the very first minute since startup and history is empty, seed
        // an immediate point so fresh installs don't show a completely blank chart.
        if self.records.is_empty() && acc.samples == 1 {
            let rec = Record {
                t: minute,
                pct,
                ma: (ua / 1000).clamp(i32::MIN as i128, i32::MAX as i128) as i32,
                mw: mw.clamp(i32::MIN as i128, i32::MAX as i128) as i32,
                mv: (uv / 1000).clamp(0, i32::MAX as i128) as i32,
                st,
                temp_dc,
            };
            self.push_record(rec);
            recorded = true;
        }
        recorded
    }

    pub fn push_record(&mut self, rec: Record) {
        if self.records.last().is_some_and(|last| rec.t <= last.t) {
            return;
        }
        let state_changed = self.last_persisted_st.is_some_and(|prev| prev != rec.st);
        self.records.push(rec);
        if self.records.len() > MAX_RECORDS {
            let drain = self.records.len() - MAX_RECORDS;
            self.records.drain(0..drain);
        }
        self.pending_lines.push(format_csv_line(rec));
        if self.pending_lines.len() >= FLUSH_BATCH_MINUTES || state_changed || self.records.len() == 1 {
            self.flush_pending();
            self.last_persisted_st = Some(rec.st);
        }
    }

    pub fn flush_pending(&mut self) {
        if self.pending_lines.is_empty() {
            return;
        }
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if fs::symlink_metadata(&self.path)
            .ok()
            .is_some_and(|m| m.file_type().is_symlink())
        {
            self.pending_lines.clear();
            return;
        }
        let opened = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&self.path);
        match opened {
            Ok(mut file) => {
                let mut ok = true;
                for line in &self.pending_lines {
                    if file.write_all(line.as_bytes()).is_err() {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    let _ = file.sync_data();
                    self.pending_lines.clear();
                }
            }
            Err(err) => {
                eprintln!("battery history append failed: {err}");
            }
        }
    }

    fn trim_old(&mut self, now: i64) {
        if now - self.last_trimmed < 3600 {
            return;
        }
        let cutoff = now - KEEP_SECONDS;
        let Some(first) = self.records.first() else {
            return;
        };
        if first.t >= cutoff {
            self.last_trimmed = now;
            return;
        }
        self.last_trimmed = now;
        self.flush_pending();
        let keep_idx = self.records.partition_point(|r| r.t < cutoff);
        self.records.drain(0..keep_idx);
        let _ = self.rewrite_file();
    }

    fn rewrite_file(&self) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("csv.tmp");
        let _ = fs::remove_file(&tmp);
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)?;
        for rec in &self.records {
            file.write_all(format_csv_line(*rec).as_bytes())?;
        }
        file.sync_all()?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    fn range_start(&self, range: &str, now: i64) -> (i64, bool) {
        match range {
            "24h" => (now - 86_400, true),
            "7d" => (now - 7 * 86_400, true),
            _ => {
                if self.records.is_empty() {
                    return (now, false);
                }
                let mut i = self.records.len() as isize - 1;
                if range == "charge" {
                    // Start of the newest run of records with the charger plugged in.
                    while i >= 0 && self.records[i as usize].st == ChargeState::Discharging {
                        i -= 1;
                    }
                    if i < 0 {
                        return (self.records[0].t, false);
                    }
                    while i > 0 && self.records[(i - 1) as usize].st != ChargeState::Discharging {
                        i -= 1;
                    }
                    return (self.records[i as usize].t, true);
                }
                // "full": last full record that later records left.
                let is_full = |k: usize| {
                    self.records[k].st == ChargeState::Full && self.records[k].pct >= FULL_PCT
                };
                while i >= 0 && is_full(i as usize) {
                    i -= 1;
                }
                while i >= 0 && !is_full(i as usize) {
                    i -= 1;
                }
                if i < 0 {
                    (self.records[0].t, false)
                } else {
                    (self.records[i as usize].t, true)
                }
            }
        }
    }

    fn estimate_seconds(&self, now: i64, live: &LiveSnapshot) -> Option<i64> {
        let last = self.records.last()?;
        let live_pct = live.pct?;
        if live.online
            || last.st != ChargeState::Discharging
            || now - last.t > 3 * STEP_SECONDS
            || live_pct <= 0
        {
            return None;
        }
        let mut i = self.records.len() - 1;
        while i > 0 {
            let cur = self.records[i];
            let prev = self.records[i - 1];
            if cur.t - prev.t <= 3 * STEP_SECONDS
                && prev.st == ChargeState::Discharging
                && prev.pct >= cur.pct
                && prev.t >= now - 3600
            {
                i -= 1;
            } else {
                break;
            }
        }
        let seconds = last.t - self.records[i].t;
        let drop = self.records[i].pct - live_pct;
        if seconds >= 600 && drop > 0 {
            Some((i64::from(live_pct) * seconds) / i64::from(drop))
        } else {
            None
        }
    }

    pub fn query(&self, range: &str, points: usize, live: LiveSnapshot) -> Result<Value, &'static str> {
        if !RANGES.contains(&range) {
            return Err("unknown_range");
        }
        let points = points.clamp(10, 1000) as i64;
        let now = if live.t > 0 { live.t } else { unix_now() };
        let (t0, found) = self.range_start(range, now);
        let span = (now - t0).max(0);
        let step = if span > points * STEP_SECONDS {
            (span / points).max(STEP_SECONDS)
        } else {
            STEP_SECONDS
        };
        let n = if span > 0 {
            usize::try_from((span + step - 1) / step).unwrap_or(0)
        } else if !self.records.is_empty() {
            1
        } else {
            0
        };

        let mut pct: Vec<Option<i32>> = vec![None; n];
        let mut mw_avg: Vec<Option<i32>> = vec![None; n];
        let mut temp: Vec<Option<i32>> = vec![None; n];
        let mut st: Vec<Option<&'static str>> = vec![None; n];
        let mut st_rank: Vec<u8> = vec![0; n];
        let mut mw_sum: Vec<i64> = vec![0; n];
        let mut mw_cnt: Vec<i64> = vec![0; n];

        let mut used: i64 = 0;
        let mut charged: i64 = 0;
        let mut on_battery_s: i64 = 0;
        let mut energy_mw_min: i64 = 0;
        let mut first_pct: Option<i32> = None;
        let mut prev_idx: Option<usize> = None;

        let start_idx = self.records.partition_point(|r| r.t < t0);
        for (idx, rec) in self.records.iter().enumerate().skip(start_idx) {
            if rec.t > now {
                break;
            }
            if n > 0 {
                let mut k = ((rec.t - t0) / step).max(0) as usize;
                if k >= n {
                    k = n - 1;
                }
                pct[k] = Some(rec.pct);
                temp[k] = Some(rec.temp_dc);
                let rank = rec.st.rank();
                if rank > st_rank[k] {
                    st_rank[k] = rank;
                    st[k] = Some(rec.st.as_str());
                }
                if rec.st == ChargeState::Discharging {
                    let drain_mw = (-rec.mw).max(0) as i64;
                    mw_sum[k] += drain_mw;
                    mw_cnt[k] += 1;
                    on_battery_s += STEP_SECONDS;
                    energy_mw_min += drain_mw;
                }
            }
            if first_pct.is_none() {
                first_pct = Some(rec.pct);
            }
            if let Some(prev) = prev_idx {
                let pr = self.records[prev];
                if rec.t - pr.t <= 3 * STEP_SECONDS {
                    let delta = i64::from(rec.pct) - i64::from(pr.pct);
                    if delta < 0 {
                        used += -delta;
                    } else {
                        charged += delta;
                    }
                }
            }
            prev_idx = Some(idx);
        }

        for k in 0..n {
            if mw_cnt[k] > 0 {
                mw_avg[k] = Some((mw_sum[k] / mw_cnt[k]) as i32);
            }
        }
        let energy_mwh = energy_mw_min / 60;
        let avg_mw = (on_battery_s > 0).then(|| (energy_mwh * 3600) / on_battery_s);
        let per_hour = (on_battery_s >= 600).then(|| (used as f64) * 3600.0 / (on_battery_s as f64));
        let estimate_s = self.estimate_seconds(now, &live);

        Ok(json!({
            "present": live.present,
            "range": range,
            "found": found,
            "first": self.records.first().map(|r| r.t),
            "now": now,
            "t0": t0,
            "t1": now,
            "step": step,
            "pct": pct,
            "mw": mw_avg,
            "temp": temp,
            "st": st,
            "stats": {
                "pct_start": first_pct,
                "pct_now": prev_idx.map(|i| self.records[i].pct),
                "used": used,
                "charged": charged,
                "on_battery_s": on_battery_s,
                "energy_mwh": energy_mwh,
                "avg_mw": avg_mw,
                "per_hour": per_hour,
            },
            "estimate_s": estimate_s,
            "current": live.to_json(),
        }))
    }
}

fn format_csv_line(r: Record) -> String {
    format!(
        "{},{},{},{},{},{},{}\n",
        r.t,
        r.pct,
        r.ma,
        r.mw,
        r.mv,
        r.st.as_str(),
        r.temp_dc
    )
}

fn parse_csv_line(line: &str) -> Option<Record> {
    let mut parts = line.trim().split(',');
    let t = parts.next()?.parse::<i64>().ok()?;
    let pct = parts.next()?.parse::<i32>().ok()?;
    let ma = parts.next()?.parse::<i32>().ok()?;
    let mw = parts.next()?.parse::<i32>().ok()?;
    let mv = parts.next()?.parse::<i32>().ok()?;
    let st_raw = parts.next()?.as_bytes().first().copied()?;
    let st = ChargeState::from_byte(st_raw)?;
    let temp_dc = parts.next().and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
    if !(0..=100).contains(&pct) || t < MIN_CLOCK_SECONDS {
        return None;
    }
    Some(Record {
        t,
        pct,
        ma,
        mw,
        mv,
        st,
        temp_dc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zwrt-batt-hist-{name}-{}-{}",
            std::process::id(),
            unix_now()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_live(t: i64, pct: i32, ma: f64, mv: f64, st: ChargeState, online: bool) -> LiveSnapshot {
        LiveSnapshot {
            present: true,
            t,
            pct: Some(pct),
            raw_pct: Some(pct),
            ma: Some(ma),
            mv: Some(mv),
            mw: Some(ma * mv / 1000.0),
            st: Some(st),
            online,
            temp_dc: Some(300),
            ..Default::default()
        }
    }

    #[test]
    fn accumulates_minutes_persists_csv_and_computes_ranges_and_estimate() {
        let dir = temp_dir("ranges");
        let base = unix_now().max(1_760_000_000) - 3600;
        let mut hist = BatteryHistory::load(&dir);

        // 5 minutes charging -> 2 minutes full -> 20 minutes discharging (100% -> 90%)
        for m in 0..5 {
            hist.push_record(Record {
                t: base + m * 60,
                pct: 90 + (m as i32) * 2,
                ma: 1000,
                mw: 4000,
                mv: 4000,
                st: ChargeState::Charging,
                temp_dc: 310,
            });
        }
        for m in 5..7 {
            hist.push_record(Record {
                t: base + m * 60,
                pct: 100,
                ma: 0,
                mw: 0,
                mv: 4350,
                st: ChargeState::Full,
                temp_dc: 300,
            });
        }
        for m in 7..27 {
            let elapsed = (m - 7) as i32;
            let pct = 100 - elapsed / 2;
            hist.push_record(Record {
                t: base + m * 60,
                pct,
                ma: -500,
                mw: -1950,
                mv: 3900,
                st: ChargeState::Discharging,
                temp_dc: 290,
            });
        }
        hist.flush_pending();

        // Reload from CSV and verify lossless persistence
        let reloaded = BatteryHistory::load(&dir);
        assert_eq!(reloaded.records.len(), 27);

        let now = base + 26 * 60;
        let live = make_live(now, 90, -500.0, 3900.0, ChargeState::Discharging, false);
        let full = reloaded.query("full", 240, live.clone()).unwrap();
        assert_eq!(full["present"], true);
        assert_eq!(full["found"], true);
        assert_eq!(full["t0"], base + 6 * 60);
        assert_eq!(full["stats"]["used"], 9);
        assert_eq!(full["stats"]["on_battery_s"], 20 * 60);
        // 10% drop over 19 minutes -> remaining 90% ~ 9 * 19 min = 10260s
        let est = full["estimate_s"].as_i64().unwrap();
        assert!(est > 9_000 && est < 12_000, "unexpected estimate_s={est}");

        let charge = reloaded.query("charge", 240, live.clone()).unwrap();
        assert_eq!(charge["found"], true);
        assert_eq!(charge["t0"], base);

        let day = reloaded.query("24h", 60, live).unwrap();
        assert_eq!(day["range"], "24h");
        assert!(day["pct"].as_array().unwrap().len() <= 61);

        // When online, estimate_s must be null
        let plugged = make_live(now, 90, 500.0, 4000.0, ChargeState::Charging, true);
        let online_res = reloaded.query("24h", 60, plugged).unwrap();
        assert!(online_res["estimate_s"].is_null());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_calibrated_capacity_mbb_and_normalizes_current_sign() {
        let dir = temp_dir("sysfs");
        let ps = dir.join("ps");
        fs::create_dir_all(ps.join("battery")).unwrap();
        fs::create_dir_all(ps.join("battery_zte")).unwrap();
        fs::create_dir_all(ps.join("usb")).unwrap();
        fs::write(ps.join("battery/type"), "Battery\n").unwrap();
        fs::write(ps.join("battery/present"), "1\n").unwrap();
        fs::write(ps.join("battery/capacity"), "47\n").unwrap();
        fs::write(ps.join("battery/status"), "Discharging\n").unwrap();
        fs::write(ps.join("battery/voltage_now"), "3900000\n").unwrap();
        fs::write(ps.join("battery/current_now"), "450000\n").unwrap(); // unsigned positive while discharging
        fs::write(ps.join("battery/temp"), "286\n").unwrap();
        fs::write(ps.join("battery/cycle_count"), "245\n").unwrap();
        fs::write(ps.join("battery/charge_full"), "9021000\n").unwrap();
        fs::write(ps.join("battery/charge_full_design"), "9787000\n").unwrap();
        fs::write(ps.join("battery_zte/type"), "Battery\n").unwrap();
        fs::write(ps.join("battery_zte/capacity_mbb"), "49\n").unwrap();
        fs::write(ps.join("usb/present"), "0\n").unwrap();

        let snap = read_live_from_root(&ps, 1_760_000_000);
        assert!(snap.present);
        assert_eq!(snap.pct, Some(49));
        assert_eq!(snap.raw_pct, Some(47));
        assert_eq!(snap.st, Some(ChargeState::Discharging));
        assert!(!snap.online);
        assert_eq!(snap.ma, Some(-450.0));
        assert_eq!(snap.temp_dc, Some(286));
        assert_eq!(snap.cycle_count, Some(245));
        assert_eq!(snap.charge_full_mah, Some(9021));
        assert_eq!(snap.charge_design_mah, Some(9787));

        let _ = fs::remove_dir_all(&dir);
    }
}
