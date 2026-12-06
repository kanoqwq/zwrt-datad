//! Daily and monthly traffic limit policy, alert state computation, and optional
//! automatic cellular disconnect when usage reaches 100% of either limit.
//!
//! Policy is persisted in `<data_dir>/traffic-limit.json` (mode `0600`) and
//! merged onto `snapshot.fields["traffic"]["limit"]` on every refresh tick so
//! both the WebUI and the U50 Pro screen UI see consistent alert/disconnect state.
use crate::model::Snapshot;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

const STORE_FILENAME: &str = "traffic-limit.json";
const MIB: u64 = 1_048_576;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Policy {
    #[serde(default)]
    pub disconnect_on_limit: bool,
    #[serde(default = "default_warn_ratio")]
    pub warn_ratio: u8,
    #[serde(default)]
    pub enforced_cycle: Option<String>,
    #[serde(default)]
    pub enforced_at: Option<i64>,
    #[serde(default)]
    pub daily_enabled: bool,
    #[serde(default)]
    pub daily_limit_bytes: u64,
    #[serde(default = "default_warn_ratio")]
    pub daily_warn_ratio: u8,
    #[serde(default)]
    pub daily_disconnect_on_limit: bool,
    #[serde(default)]
    pub daily_enforced_date: Option<String>,
    #[serde(default)]
    pub daily_enforced_at: Option<i64>,
}

fn default_warn_ratio() -> u8 {
    80
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            disconnect_on_limit: false,
            warn_ratio: default_warn_ratio(),
            enforced_cycle: None,
            enforced_at: None,
            daily_enabled: false,
            daily_limit_bytes: 0,
            daily_warn_ratio: default_warn_ratio(),
            daily_disconnect_on_limit: false,
            daily_enforced_date: None,
            daily_enforced_at: None,
        }
    }
}

#[derive(Default, Debug)]
pub struct PolicyUpdate {
    pub monthly_touched: bool,
    pub disconnect_on_limit: Option<bool>,
    pub warn_ratio: Option<u8>,
    pub daily_enabled: Option<bool>,
    pub daily_limit_bytes: Option<u64>,
    pub daily_warn_ratio: Option<u8>,
    pub daily_disconnect_on_limit: Option<bool>,
}

struct Store {
    path: Option<PathBuf>,
    policy: Policy,
}

impl Store {
    fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(STORE_FILENAME);
        let mut policy = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Policy>(&s).ok())
            .unwrap_or_default();
        policy.warn_ratio = policy.warn_ratio.clamp(1, 100);
        policy.daily_warn_ratio = policy.daily_warn_ratio.clamp(1, 100);
        Self {
            path: Some(path),
            policy,
        }
    }

    fn persist(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let Ok(body) = serde_json::to_vec_pretty(&self.policy) else {
            return;
        };
        let tmp = path.with_extension("tmp");
        if fs::write(&tmp, &body).is_ok() {
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
            let _ = fs::rename(&tmp, path);
        }
    }
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();

fn store() -> &'static Mutex<Store> {
    STORE.get_or_init(|| {
        Mutex::new(Store {
            path: None,
            policy: Policy::default(),
        })
    })
}

/// Initialize the persistent traffic limit policy store from `data_dir`.
pub fn init(data_dir: &Path) {
    let loaded = Store::load(data_dir);
    let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
    *guard = loaded;
}

/// Update monthly and/or daily policy after `traffic.set_limit` succeeds.
/// Resets enforcement markers for whichever scope was edited so new limits start fresh.
pub fn apply_update(update: PolicyUpdate) {
    let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
    if update.monthly_touched
        || update.disconnect_on_limit.is_some()
        || update.warn_ratio.is_some()
    {
        if let Some(d) = update.disconnect_on_limit {
            guard.policy.disconnect_on_limit = d;
        }
        if let Some(r) = update.warn_ratio {
            guard.policy.warn_ratio = r.clamp(1, 100);
        }
        guard.policy.enforced_cycle = None;
        guard.policy.enforced_at = None;
    }
    let daily_touched = update.daily_enabled.is_some()
        || update.daily_limit_bytes.is_some()
        || update.daily_warn_ratio.is_some()
        || update.daily_disconnect_on_limit.is_some();
    if daily_touched {
        if let Some(en) = update.daily_enabled {
            guard.policy.daily_enabled = en;
        }
        if let Some(b) = update.daily_limit_bytes {
            guard.policy.daily_limit_bytes = b;
        }
        if let Some(r) = update.daily_warn_ratio {
            guard.policy.daily_warn_ratio = r.clamp(1, 100);
        }
        if let Some(d) = update.daily_disconnect_on_limit {
            guard.policy.daily_disconnect_on_limit = d;
        }
        guard.policy.daily_enforced_date = None;
        guard.policy.daily_enforced_at = None;
    }
    guard.persist();
}

pub fn current_disconnect_on_limit() -> bool {
    store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .policy
        .disconnect_on_limit
}

pub fn parse_bool_param(value: Option<&Value>) -> Result<Option<bool>, &'static str> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(Value::Number(n)) if n.as_i64() == Some(0) => Ok(Some(false)),
        Some(Value::Number(n)) if n.as_i64() == Some(1) => Ok(Some(true)),
        Some(Value::String(s)) if matches!(s.as_str(), "0" | "false" | "off") => Ok(Some(false)),
        Some(Value::String(s)) if matches!(s.as_str(), "1" | "true" | "on") => Ok(Some(true)),
        _ => Err("boolean parameter expected"),
    }
}

/// Parse ZTE/ZWRT `limit.value` into exact bytes.
/// Matches `settings-models.js`: `"102400"` => 100 GiB (MiB * 1_048_576),
/// `"100_1024"` => 100 * 1024 MiB. Also tolerates raw byte values >= 1 GiB.
pub fn parse_limit_bytes(raw: &Value) -> Option<u64> {
    let s = match raw {
        Value::String(v) => v.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    if s.is_empty() {
        return None;
    }
    if let Some((a, b)) = s.split_once('_') {
        let a: f64 = a.parse().ok()?;
        let b: f64 = b.parse().ok()?;
        if !a.is_finite() || !b.is_finite() || a <= 0.0 || b <= 0.0 {
            return None;
        }
        return Some((a * b * MIB as f64).round() as u64);
    }
    let val: f64 = s.parse().ok()?;
    if !val.is_finite() || val <= 0.0 {
        return None;
    }
    if val >= 1_073_741_824.0 {
        Some(val.round() as u64)
    } else {
        Some((val * MIB as f64).round() as u64)
    }
}

fn local_date_and_cycle(clear_day: u32) -> (String, String) {
    let day_anchor = clear_day.clamp(1, 31);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&now, &mut tm);
    }
    let year = tm.tm_year + 1900;
    let month = tm.tm_mon + 1;
    let mday = tm.tm_mday.max(1) as u32;
    let date_key = format!("{year:04}-{month:02}-{mday:02}");

    let mut cy = year;
    let mut cm = month;
    if mday < day_anchor {
        if cm == 1 {
            cm = 12;
            cy -= 1;
        } else {
            cm -= 1;
        }
    }
    let cycle_key = format!("{cy:04}-{cm:02}@d{day_anchor}");
    (date_key, cycle_key)
}

fn is_wan_connected(snapshot: &Snapshot) -> bool {
    let status = snapshot
        .fields
        .get("net")
        .and_then(|n| n.get("wan_status"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    status == "1" || (status.contains("connected") && !status.contains("disconnect"))
}

fn calc_alert(enabled: bool, used: u64, limit: u64, ratio: u8) -> (&'static str, f64) {
    let percent = if limit > 0 {
        ((used as f64 * 1000.0) / limit as f64).round() / 10.0
    } else {
        0.0
    };
    let level = if !enabled || limit == 0 {
        "none"
    } else if used >= limit {
        "exceeded"
    } else if used.saturating_mul(100) >= limit.saturating_mul(u64::from(ratio)) {
        "warn"
    } else {
        "none"
    };
    (level, percent)
}

fn alert_rank(level: &str) -> u8 {
    match level {
        "exceeded" => 2,
        "warn" => 1,
        _ => 0,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Evaluation {
    pub should_disconnect: bool,
    pub disconnect_reason: &'static str,
    pub used_bytes: u64,
    pub limit_bytes: u64,
}

fn evaluate_inner(
    snapshot: &mut Snapshot,
    store: &mut Store,
    date_key: &str,
    cycle_key: &str,
) -> Evaluation {
    let wan_connected = is_wan_connected(snapshot);
    let Some(traffic) = snapshot.fields.get_mut("traffic").and_then(Value::as_object_mut) else {
        return Evaluation {
            should_disconnect: false,
            disconnect_reason: "",
            used_bytes: 0,
            limit_bytes: 0,
        };
    };

    let month_rx = traffic
        .get("month_rx_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let month_tx = traffic
        .get("month_tx_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let month_used = month_rx.saturating_add(month_tx);

    let day_rx = traffic
        .get("today_rx_bytes")
        .or_else(|| traffic.get("day_rx_bytes"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let day_tx = traffic
        .get("today_tx_bytes")
        .or_else(|| traffic.get("day_tx_bytes"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let day_used = day_rx.saturating_add(day_tx);

    let limit_entry = traffic
        .entry("limit".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(limit) = limit_entry.as_object_mut() else {
        return Evaluation {
            should_disconnect: false,
            disconnect_reason: "",
            used_bytes: month_used,
            limit_bytes: 0,
        };
    };

    // --- Monthly evaluation ---
    let month_enabled = match limit.get("enable") {
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "1" || s == "true",
        _ => false,
    };
    let month_limit = limit.get("value").and_then(parse_limit_bytes).unwrap_or(0);
    let month_ratio = limit
        .get("ratio")
        .and_then(Value::as_u64)
        .filter(|&r| (1..=100).contains(&r))
        .map(|r| r as u8)
        .unwrap_or(store.policy.warn_ratio);
    let (month_level, month_pct) =
        calc_alert(month_enabled, month_used, month_limit, month_ratio);

    // --- Daily evaluation ---
    let day_enabled = store.policy.daily_enabled && store.policy.daily_limit_bytes > 0;
    let day_limit = store.policy.daily_limit_bytes;
    let day_ratio = store.policy.daily_warn_ratio;
    let (day_level, day_pct) = calc_alert(day_enabled, day_used, day_limit, day_ratio);

    // --- Reset stale enforcement locks ---
    let mut dirty = false;
    if store.policy.enforced_cycle.is_some()
        && (store.policy.enforced_cycle.as_deref() != Some(cycle_key)
            || !month_enabled
            || month_limit == 0
            || month_used < month_limit)
    {
        store.policy.enforced_cycle = None;
        store.policy.enforced_at = None;
        dirty = true;
    }
    if store.policy.daily_enforced_date.is_some()
        && (store.policy.daily_enforced_date.as_deref() != Some(date_key)
            || !day_enabled
            || day_limit == 0
            || day_used < day_limit)
    {
        store.policy.daily_enforced_date = None;
        store.policy.daily_enforced_at = None;
        dirty = true;
    }

    let now_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let mut trigger_month = false;
    let mut trigger_day = false;

    if month_enabled
        && store.policy.disconnect_on_limit
        && month_limit > 0
        && month_used >= month_limit
        && wan_connected
        && store.policy.enforced_cycle.as_deref() != Some(cycle_key)
    {
        store.policy.enforced_cycle = Some(cycle_key.to_owned());
        store.policy.enforced_at = Some(now_ts);
        trigger_month = true;
        dirty = true;
    }
    if day_enabled
        && store.policy.daily_disconnect_on_limit
        && day_limit > 0
        && day_used >= day_limit
        && wan_connected
        && store.policy.daily_enforced_date.as_deref() != Some(date_key)
    {
        store.policy.daily_enforced_date = Some(date_key.to_owned());
        store.policy.daily_enforced_at = Some(now_ts);
        trigger_day = true;
        dirty = true;
    }
    if dirty {
        store.persist();
    }

    let month_auto_disconnected = store.policy.enforced_cycle.as_deref() == Some(cycle_key);
    let day_auto_disconnected = store.policy.daily_enforced_date.as_deref() == Some(date_key);

    // Combined alert level & scope (worst of daily & monthly).
    let (combined_level, alert_scope) = match (alert_rank(day_level), alert_rank(month_level)) {
        (0, 0) => ("none", "none"),
        (d, m) if d > m => (day_level, "day"),
        (d, m) if m > d => (month_level, "month"),
        _ => (day_level, "both"),
    };

    limit.insert("limit_bytes".into(), json!(month_limit));
    limit.insert("used_bytes".into(), json!(month_used));
    limit.insert("ratio".into(), json!(month_ratio));
    limit.insert("percent".into(), json!(month_pct));
    limit.insert("month_alert_level".into(), json!(month_level));
    limit.insert("alert_level".into(), json!(combined_level));
    limit.insert("alert_scope".into(), json!(alert_scope));
    limit.insert(
        "disconnect_on_limit".into(),
        json!(store.policy.disconnect_on_limit),
    );
    limit.insert("auto_disconnected".into(), json!(month_auto_disconnected));
    limit.insert(
        "daily".into(),
        json!({
            "enable": store.policy.daily_enabled,
            "limit_bytes": day_limit,
            "used_bytes": day_used,
            "ratio": day_ratio,
            "percent": day_pct,
            "disconnect_on_limit": store.policy.daily_disconnect_on_limit,
            "auto_disconnected": day_auto_disconnected,
            "alert_level": day_level,
        }),
    );

    let should_disconnect = trigger_day || trigger_month;
    let disconnect_reason = match (trigger_day, trigger_month) {
        (true, true) => "今日与本月流量均已达限额，已自动断开移动数据",
        (true, false) => "今日流量已达限额，已自动断开移动数据",
        (false, true) => "本月流量已达限额，已自动断开移动数据",
        (false, false) => "",
    };
    let (used_bytes, limit_bytes) = if trigger_day && !trigger_month {
        (day_used, day_limit)
    } else {
        (month_used, month_limit)
    };

    Evaluation {
        should_disconnect,
        disconnect_reason,
        used_bytes,
        limit_bytes,
    }
}

/// Enrich `snapshot.fields["traffic"]["limit"]` with daily + monthly alert fields
/// and check whether automatic cellular disconnect should fire once for today/this cycle.
pub fn evaluate_and_enrich(snapshot: &mut Snapshot) -> Evaluation {
    let clear_day = snapshot
        .fields
        .get("traffic")
        .and_then(|t| t.get("clear_day"))
        .and_then(|c| c.get("clearday"))
        .and_then(Value::as_u64)
        .unwrap_or(1) as u32;
    let (date_key, cycle_key) = local_date_and_cycle(clear_day);
    let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
    evaluate_inner(snapshot, &mut guard, &date_key, &cycle_key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DatadVersion;

    fn sample_snapshot(
        day_gib: u64,
        month_gib: u64,
        limit_mib: &str,
        enabled: i64,
        wan: &str,
    ) -> Snapshot {
        let mut fields = Map::new();
        fields.insert("net".into(), json!({"wan_status": wan}));
        fields.insert(
            "traffic".into(),
            json!({
                "today_rx_bytes": day_gib * 1_073_741_824,
                "today_tx_bytes": 0,
                "month_rx_bytes": month_gib * 1_073_741_824,
                "month_tx_bytes": 0,
                "limit": {"enable": enabled, "type": 1, "value": limit_mib, "ratio": 80},
                "clear_day": {"clearday": 1, "enable": 1}
            }),
        );
        Snapshot {
            ts: 0,
            datad: DatadVersion::default(),
            fields,
        }
    }

    #[test]
    fn parses_mib_and_underscore_and_raw_byte_limits() {
        assert_eq!(parse_limit_bytes(&json!("102400")), Some(100 * 1_073_741_824));
        assert_eq!(
            parse_limit_bytes(&json!("100_1024")),
            Some(100 * 1_073_741_824)
        );
        assert_eq!(
            parse_limit_bytes(&json!("107374182400")),
            Some(100 * 1_073_741_824)
        );
        assert_eq!(parse_limit_bytes(&json!("0")), None);
    }

    #[test]
    fn daily_and_monthly_limits_work_independently_and_together() {
        let mut st = Store {
            path: None,
            policy: Policy {
                disconnect_on_limit: false,
                warn_ratio: 80,
                daily_enabled: true,
                daily_limit_bytes: 10 * 1_073_741_824, // 10 GiB daily
                daily_warn_ratio: 80,
                daily_disconnect_on_limit: true,
                ..Policy::default()
            },
        };

        // Day 9 GiB (warn 90%), Month 50/100 GiB (none) => combined warn scope=day.
        let mut s1 = sample_snapshot(9, 50, "102400", 1, "ipv4_ipv6_connected");
        let e1 = evaluate_inner(&mut s1, &mut st, "2026-12-06", "2026-12@d1");
        assert!(!e1.should_disconnect);
        assert_eq!(s1.fields["traffic"]["limit"]["alert_level"], "warn");
        assert_eq!(s1.fields["traffic"]["limit"]["alert_scope"], "day");
        assert_eq!(s1.fields["traffic"]["limit"]["daily"]["alert_level"], "warn");

        // Day 11 GiB (>=10 GiB) with daily_disconnect=true => disconnects ONCE today.
        let mut s2 = sample_snapshot(11, 50, "102400", 1, "ipv4_ipv6_connected");
        let e2 = evaluate_inner(&mut s2, &mut st, "2026-12-06", "2026-12@d1");
        assert!(e2.should_disconnect);
        assert_eq!(s2.fields["traffic"]["limit"]["alert_level"], "exceeded");
        assert_eq!(s2.fields["traffic"]["limit"]["alert_scope"], "day");
        assert_eq!(
            s2.fields["traffic"]["limit"]["daily"]["auto_disconnected"],
            true
        );

        // Same day reconnect -> does NOT re-disconnect.
        let mut s3 = sample_snapshot(12, 50, "102400", 1, "ipv4_ipv6_connected");
        assert!(!evaluate_inner(&mut s3, &mut st, "2026-12-06", "2026-12@d1").should_disconnect);

        // Next day: daily lock resets; monthly also exceeds with disconnect_on_limit=true.
        st.policy.disconnect_on_limit = true;
        let mut s4 = sample_snapshot(11, 105, "102400", 1, "ipv4_ipv6_connected");
        let e4 = evaluate_inner(&mut s4, &mut st, "2026-12-07", "2026-12@d1");
        assert!(e4.should_disconnect);
        assert_eq!(s4.fields["traffic"]["limit"]["alert_scope"], "both");
    }
}
