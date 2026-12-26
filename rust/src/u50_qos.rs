//! Publish one coherent, identified data session. Never combine an IMS QCI or
//! an old log's AMBR with a different DIAG session.
//!
//! Because 5GS/EPS NAS only transmits `PDU Session Establishment Accept` (which
//! carries 5QI/QCI and Session-AMBR) when a session is established or modified,
//! a datad/diag-worker restart or reboot after modem attach leaves live
//! `qos_sessions` empty until the next reconnect. We therefore persist the last
//! valid session QoS per `(iccid, mcc, mnc, domain)` in `qos-cache.json` (only
//! written when values change) and serve it exclusively while cellular WAN is
//! connected on the same SIM, PLMN, NAS domain, and APN.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

const CACHE_FILE: &str = "qos-cache.json";
const MAX_CACHE_ENTRIES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct CachedQos {
    iccid: String,
    mcc: i64,
    mnc: i64,
    domain: String,
    #[serde(default)]
    apn: String,
    #[serde(default)]
    wan_apn: String,
    qci: u64,
    #[serde(default)]
    ambr_dl: String,
    #[serde(default)]
    ambr_ul: String,
    #[serde(default)]
    session_id: u64,
    #[serde(default)]
    sampled_at: u64,
    #[serde(default)]
    updated_at: u64,
}

#[derive(Default)]
struct QosCacheStore {
    path: Option<PathBuf>,
    loaded: bool,
    entries: Vec<CachedQos>,
}

static QOS_CACHE: OnceLock<Mutex<QosCacheStore>> = OnceLock::new();

fn cache_store() -> &'static Mutex<QosCacheStore> {
    QOS_CACHE.get_or_init(|| Mutex::new(QosCacheStore::default()))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn init_cache_dir(data_dir: &Path) {
    let path = data_dir.join(CACHE_FILE);
    let mut store = cache_store().lock().unwrap_or_else(|e| e.into_inner());
    if store.path.as_ref() == Some(&path) && store.loaded {
        return;
    }
    store.entries = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<CachedQos>>(&raw).ok())
        .unwrap_or_default();
    if store.entries.len() > MAX_CACHE_ENTRIES {
        store.entries.truncate(MAX_CACHE_ENTRIES);
    }
    store.path = Some(path);
    store.loaded = true;
}

fn persist_entries(path: &Path, entries: &[CachedQos]) {
    let Ok(bytes) = serde_json::to_vec(entries) else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    let tmp = parent.join(format!(".{CACHE_FILE}.tmp.{}", std::process::id()));
    if let Ok(mut file) = fs::File::create(&tmp) {
        if file.write_all(&bytes).is_ok() {
            let _ = file.sync_all();
            drop(file);
            if fs::rename(&tmp, path).is_err() {
                let _ = fs::remove_file(&tmp);
            }
            return;
        }
    }
    let _ = fs::remove_file(&tmp);
}

fn domain_for_rat(rat: &str, hint: Option<&str>) -> &'static str {
    match rat.to_ascii_uppercase().as_str() {
        "SA" | "NR" | "NR5G" | "5G" => "5gs",
        "LTE" | "LTE_CA" | "LTE_A" => "eps",
        "NSA" | "ENDC" | "LTE-NSA" => match hint {
            Some("5gs") => "5gs",
            _ => "eps",
        },
        _ => "",
    }
}

pub fn wan_status_connected(wan_status: &str) -> bool {
    let lower = wan_status.trim().to_ascii_lowercase();
    !lower.is_empty() && lower.contains("connected") && !lower.contains("disconnect")
}

fn apn_compatible(active_apn: &str, cached_apn: &str) -> bool {
    let a = active_apn.trim();
    let c = cached_apn.trim();
    if a.is_empty() || c.is_empty() {
        return true;
    }
    let a_head = a.split('.').next().unwrap_or(a);
    let c_head = c.split('.').next().unwrap_or(c);
    a.eq_ignore_ascii_case(c) || a_head.eq_ignore_ascii_case(c_head)
}

pub fn state_with_cache(
    signaling: &Value,
    rat: &str,
    wan_connected: bool,
    iccid: &str,
    mcc: i64,
    mnc: i64,
    active_apn: &str,
    fallback: impl FnOnce() -> crate::qos::Values,
) -> Value {
    let live = state(signaling, rat, fallback);
    let hint_domain = live
        .get("domain")
        .and_then(Value::as_str)
        .or_else(|| signaling.get("qos_domain").and_then(Value::as_str));
    let domain = domain_for_rat(rat, hint_domain);
    let norm_iccid = iccid.trim();

    if live.get("available").and_then(Value::as_bool) == Some(true) {
        let mut live = live;
        let qci = live.get("qci").and_then(Value::as_u64).unwrap_or(0);
        let mut ambr_dl = live
            .get("ambr_dl")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut ambr_ul = live
            .get("ambr_ul")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if wan_connected
            && !domain.is_empty()
            && (qci > 0 || !ambr_dl.is_empty() || !ambr_ul.is_empty())
        {
            let apn = live
                .get("apn")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(active_apn)
                .trim()
                .to_owned();
            let norm_wan_apn = active_apn.trim().to_owned();
            let session_id = live.get("session_id").and_then(Value::as_u64).unwrap_or(0);
            let sampled_at = live
                .get("sampled_at")
                .and_then(Value::as_u64)
                .unwrap_or_else(now_unix);
            let mut store = cache_store().lock().unwrap_or_else(|e| e.into_inner());
            let mut changed = true;
            if let Some(pos) = store.entries.iter().position(|e| {
                e.iccid == norm_iccid && e.mcc == mcc && e.mnc == mnc && e.domain == domain
            }) {
                let prev = &store.entries[pos];
                let same_apn = apn_compatible(&apn, &prev.apn)
                    || (!norm_wan_apn.is_empty()
                        && !prev.wan_apn.is_empty()
                        && apn_compatible(&norm_wan_apn, &prev.wan_apn));
                // Preserve cached AMBR if a partial live NAS message (e.g. N26 TAU mapped EPS
                // or Modify Bearer QCI-only update) omitted AMBR on the same SIM/PLMN/domain/APN.
                if ambr_dl.is_empty()
                    && ambr_ul.is_empty()
                    && !prev.ambr_dl.is_empty()
                    && same_apn
                {
                    ambr_dl = prev.ambr_dl.clone();
                    ambr_ul = prev.ambr_ul.clone();
                    if let Some(obj) = live.as_object_mut() {
                        obj.insert("ambr_dl".into(), json!(ambr_dl));
                        obj.insert("ambr_ul".into(), json!(ambr_ul));
                    }
                }
                if prev.qci == qci
                    && prev.ambr_dl == ambr_dl
                    && prev.ambr_ul == ambr_ul
                    && prev.apn.eq_ignore_ascii_case(&apn)
                    && prev.wan_apn.eq_ignore_ascii_case(&norm_wan_apn)
                {
                    changed = false;
                } else {
                    store.entries.remove(pos);
                }
            }
            if changed {
                store.entries.insert(
                    0,
                    CachedQos {
                        iccid: norm_iccid.to_owned(),
                        mcc,
                        mnc,
                        domain: domain.to_owned(),
                        apn,
                        wan_apn: norm_wan_apn,
                        qci,
                        ambr_dl,
                        ambr_ul,
                        session_id,
                        sampled_at,
                        updated_at: now_unix(),
                    },
                );
                if store.entries.len() > MAX_CACHE_ENTRIES {
                    store.entries.truncate(MAX_CACHE_ENTRIES);
                }
                if let Some(path) = store.path.clone() {
                    persist_entries(&path, &store.entries);
                }
            }
        }
        return live;
    }

    let reason = live.get("reason").and_then(Value::as_str).unwrap_or_default();
    if !wan_connected || domain.is_empty() || reason == "multiple_data_sessions" {
        return live;
    }

    let store = cache_store().lock().unwrap_or_else(|e| e.into_inner());
    let matched = store.entries.iter().find(|e| {
        e.iccid == norm_iccid
            && e.mcc == mcc
            && e.mnc == mnc
            && e.domain == domain
            && (apn_compatible(active_apn, &e.apn)
                || (!e.wan_apn.is_empty() && apn_compatible(active_apn, &e.wan_apn)))
    });
    if let Some(c) = matched {
        return json!({
            "qci": c.qci,
            "ambr_dl": c.ambr_dl,
            "ambr_ul": c.ambr_ul,
            "available": true,
            "cached": true,
            "source": "diag_nas_cache",
            "reason": "",
            "apn": c.apn,
            "session_id": c.session_id,
            "domain": c.domain,
            "sampled_at": c.sampled_at
        });
    }
    live
}

fn data_apn(apn: &str) -> bool {
    if apn.is_empty()
        || apn.len() > 100
        || !apn
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
    {
        return false;
    }
    let first = apn.split('.').next().unwrap_or_default();
    ![
        "ims",
        "sos",
        "emergency",
        "sos-emergency",
        "emergency-service",
    ]
    .iter()
    .any(|name| first.eq_ignore_ascii_case(name))
}

fn mbps(value: u64) -> String {
    // NAS rates are integer kbps or larger. Keep exact 3-digit Mbps values.
    format!("{}.{:03}", value / 1_000_000, value % 1_000_000 / 1000)
}

pub fn state(signaling: &Value, rat: &str, fallback: impl FnOnce() -> crate::qos::Values) -> Value {
    if signaling.get("available").and_then(Value::as_bool) != Some(true)
        || signaling.get("qos_version").and_then(Value::as_u64) != Some(1)
        || !matches!(
            signaling.get("qos_domain").and_then(Value::as_str),
            Some("5gs" | "eps")
        )
    {
        let fallback = fallback();
        let available =
            fallback.qci > 0 || !fallback.ambr_dl.is_empty() || !fallback.ambr_ul.is_empty();
        return json!({"qci":fallback.qci,"ambr_dl":fallback.ambr_dl,"ambr_ul":fallback.ambr_ul,
            "available":available,"source":if available {"oem_key_log"} else {"unavailable"},
            "reason":if available {""} else {"no_oem_qos_sample"}});
    }
    let domain = signaling["qos_domain"].as_str().unwrap_or_default();
    let unavailable = |reason: &str| {
        json!({"qci":0,"ambr_dl":"","ambr_ul":"","available":false,
        "source":"diag_nas","reason":reason})
    };
    let compatible = match rat.to_ascii_uppercase().as_str() {
        "SA" | "NR" | "NR5G" | "5G" => domain == "5gs",
        "LTE" | "LTE_CA" | "LTE_A" => domain == "eps",
        "NSA" | "ENDC" | "LTE-NSA" => true, // NSA radio hints cannot change the NAS domain.
        _ => false,
    };
    if !compatible {
        return unavailable("waiting_current_nas_domain");
    }
    let Some(rows) = signaling.get("qos_sessions").and_then(Value::as_array) else {
        return unavailable("waiting_data_session");
    };
    let mut candidates = rows.iter().take(32).filter(|row| {
        let id = row.get("id").and_then(Value::as_u64).unwrap_or(0);
        row.get("domain").and_then(Value::as_str) == Some(domain)
            && (if domain == "eps" { 5..=15 } else { 1..=15 }).contains(&id)
            && row.get("apn").and_then(Value::as_str).is_some_and(data_apn)
    });
    let Some(row) = candidates.next() else {
        return unavailable("waiting_data_session");
    };
    if candidates.next().is_some() {
        return unavailable("multiple_data_sessions");
    }
    let qci = row
        .get("qci")
        .and_then(Value::as_u64)
        .filter(|v| (1..=255).contains(v))
        .unwrap_or(0);
    let ambr = row
        .get("ambr_dl_bps")
        .and_then(Value::as_u64)
        .zip(row.get("ambr_ul_bps").and_then(Value::as_u64))
        .filter(|(dl, ul)| dl % 1000 == 0 && ul % 1000 == 0);
    if qci == 0 && ambr.is_none() {
        return unavailable("waiting_data_qos");
    }
    json!({"qci":qci,"ambr_dl":ambr.map(|v|mbps(v.0)).unwrap_or_default(),
        "ambr_ul":ambr.map(|v|mbps(v.1)).unwrap_or_default(),"available":true,
        "source":"diag_nas","reason":"","apn":row["apn"],"session_id":row["id"],
        "domain":domain,"sampled_at":row.get("sampled_at").and_then(Value::as_u64)})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn diag(rows: Value) -> Value {
        json!({"available":true,"qos_version":1,"qos_domain":"5gs","qos_sessions":rows})
    }
    fn data() -> Value {
        json!({"domain":"5gs","id":1,"qci":9,"apn":"internet","ambr_dl_bps":1_000_000_000u64,"ambr_ul_bps":200_000_000u64})
    }
    fn old() -> crate::qos::Values {
        crate::qos::Values {
            qci: 8,
            ambr_dl: "64.000".into(),
            ambr_ul: "32.000".into(),
        }
    }
    #[test]
    fn complete_session_uses_mbps_and_ims_never_overwrites_it() {
        let ims = json!({"domain":"5gs","id":2,"qci":5,"apn":"ims.mnc001.mcc460.gprs","ambr_dl_bps":100_000_000,"ambr_ul_bps":100_000_000});
        let value = state(&diag(json!([data(), ims])), "SA", old);
        assert_eq!(value["qci"], 9);
        assert_eq!(value["ambr_dl"], "1000.000");
        assert_eq!(value["ambr_ul"], "200.000");
        assert_eq!(value["source"], "diag_nas");
    }
    #[test]
    fn releases_unknown_apns_and_domain_changes_never_resurrect_old_log_rates() {
        for rows in [
            json!([]),
            json!([{ "domain":"5gs","id":1,"qci":9,"apn":"" }]),
            json!([{ "domain":"5gs","id":2,"qci":5,"apn":"ims" }]),
        ] {
            assert_eq!(state(&diag(rows), "SA", old)["available"], false);
        }
        assert_eq!(
            state(&diag(json!([data()])), "LTE", old)["available"],
            false
        );
        assert_eq!(
            state(&diag(json!([data()])), "ENDC", old)["available"],
            true
        );
    }
    #[test]
    fn partial_diag_data_cannot_be_completed_from_another_source() {
        let mut row = data();
        row.as_object_mut().unwrap().remove("ambr_ul_bps");
        let value = state(&diag(json!([row])), "SA", old);
        assert_eq!(value["qci"], 9);
        assert_eq!(value["ambr_dl"], "");
        assert_eq!(value["ambr_ul"], "");
        assert_eq!(
            state(&diag(json!([data(), data()])), "SA", old)["available"],
            false
        );
    }
    #[test]
    fn legacy_log_fallback_and_true_zero_rates_are_retained() {
        assert_eq!(state(&Value::Null, "SA", old)["ambr_dl"], "64.000");
        let mut row = data();
        row["ambr_dl_bps"] = json!(0);
        row["ambr_ul_bps"] = json!(0);
        assert_eq!(state(&diag(json!([row])), "SA", old)["ambr_dl"], "0.000");
    }

    #[test]
    fn live_nas_never_reads_fallback_logs_and_eps_keeps_the_same_contract() {
        let mut row = data();
        row["domain"] = json!("eps");
        row["id"] = json!(5);
        let mut source = diag(json!([row]));
        source["qos_domain"] = json!("eps");
        let value = state(&source, "LTE", || panic!("live NAS must not scan OEM logs"));
        assert_eq!(value["qci"], 9);
        assert_eq!(value["ambr_dl"], "1000.000");
        assert_eq!(value["domain"], "eps");
        assert!(!data_apn("IMS.mnc001.mcc460.gprs"));
    }

    #[test]
    fn persistent_qos_cache_survives_restart_and_isolates_sim_domain_and_wan() {
        let dir = std::env::temp_dir().join(format!("u50-qos-cache-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        {
            let mut store = cache_store().lock().unwrap_or_else(|e| e.into_inner());
            *store = QosCacheStore::default();
        }
        init_cache_dir(&dir);

        // Live capture populates persistent disk cache.
        let live = state_with_cache(
            &diag(json!([data()])),
            "SA",
            true,
            "898601234567890",
            460,
            1,
            "internet",
            crate::qos::Values::default,
        );
        assert_eq!(live["available"], true);
        assert_eq!(live["source"], "diag_nas");
        assert!(dir.join(CACHE_FILE).is_file());

        // Simulate process restart by clearing in-memory store and re-initializing from disk.
        {
            let mut store = cache_store().lock().unwrap_or_else(|e| e.into_inner());
            *store = QosCacheStore::default();
        }
        init_cache_dir(&dir);

        // Empty live diag_nas while connected on same SIM/PLMN/5GS serves cached QoS.
        let restored = state_with_cache(
            &diag(json!([])),
            "SA",
            true,
            "898601234567890",
            460,
            1,
            "internet",
            crate::qos::Values::default,
        );
        assert_eq!(restored["available"], true);
        assert_eq!(restored["cached"], true);
        assert_eq!(restored["source"], "diag_nas_cache");
        assert_eq!(restored["qci"], 9);
        assert_eq!(restored["ambr_dl"], "1000.000");

        // Disconnected WAN, different SIM, different RAT domain, or different APN must NOT reuse cache.
        assert_eq!(
            state_with_cache(&diag(json!([])), "SA", false, "898601234567890", 460, 1, "internet", crate::qos::Values::default)["available"],
            false
        );
        assert_eq!(
            state_with_cache(&diag(json!([])), "SA", true, "898699999999999", 460, 1, "internet", crate::qos::Values::default)["available"],
            false
        );
        assert_eq!(
            state_with_cache(&diag(json!([])), "LTE", true, "898601234567890", 460, 1, "internet", crate::qos::Values::default)["available"],
            false
        );
        assert_eq!(
            state_with_cache(&diag(json!([])), "SA", true, "898601234567890", 460, 1, "privateapn", crate::qos::Values::default)["available"],
            false
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
