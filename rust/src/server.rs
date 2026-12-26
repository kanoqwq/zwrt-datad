use crate::{
    auth::{self, Sessions},
    battery_history::BatteryHistory,
    charge_control::{ChargeControl, ChargeMode},
    cloud::{Cloud, RemoteFeatures, Update as CloudUpdate},
    model::{DatadVersion, Snapshot, UbusCall},
    neighbor_manager::Manager as NeighborManager,
    ota::{self, Config as OtaConfig, Ota},
    reboot_schedule::{self, Schedule},
    sms_forward::{self, Forwarder, Update as SmsForwardUpdate},
    speedtest::SpeedTest,
    state,
    task_schedule::{TaskInput, TaskSchedule},
    traffic_history::{History, Usage},
    webshell::WebShell,
};
use anyhow::Result;
use axum::{
    Json, Router,
    extract::rejection::JsonRejection,
    extract::{ConnectInfo, Request, WebSocketUpgrade},
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response, Sse, sse::Event},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    convert::Infallible,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Mutex, RwLock, Semaphore, watch},
};
use tokio_stream::{StreamExt, wrappers::WatchStream};
use tower_http::limit::RequestBodyLimitLayer;

#[derive(Clone)]
pub struct App {
    pub(crate) inner: Arc<Inner>,
}
pub(crate) struct Inner {
    snapshot: RwLock<Snapshot>,
    tx: watch::Sender<Snapshot>,
    interval_ms: AtomicU64,
    refresh_gate: Mutex<()>,
    refreshed_at: std::sync::Mutex<std::time::Instant>,
    pub(crate) _data_dir: PathBuf,
    identity: crate::identity::Identity,
    efs: crate::efs::Efs,
    static_leases: Mutex<crate::static_leases::Store>,
    adblock: Mutex<crate::adblock::Store>,
    powerbank: Mutex<crate::u50_powerbank::Store>,
    ui_theme: Mutex<crate::ui_theme::Store>,
    wifi_repeater: Arc<std::sync::Mutex<crate::wifi_repeater::Store>>,
    cat_keeper: Arc<std::sync::Mutex<crate::cat_keeper::Store>>,
    cat_download: Arc<std::sync::Mutex<crate::cat_keeper::DownloadState>>,
    token: Option<String>,
    sessions: Mutex<Sessions>,
    device_session: Mutex<Option<DeviceSession>>,
    sse_slots: Arc<Semaphore>,
    signal_slots: Arc<Semaphore>,
    cloud: RwLock<Cloud>,
    pub(crate) ota: Mutex<Ota>,
    ota_view: watch::Receiver<Value>,
    neighbor: Mutex<NeighborManager>,
    webshell: WebShell,
    activity: Arc<Mutex<crate::activity::Journal>>,
    recovery: Arc<Mutex<crate::network_recovery::Recovery>>,
    history: Mutex<History>,
    history_tx: watch::Sender<Vec<Usage>>,
    battery_history: Mutex<BatteryHistory>,
    charge_control: Mutex<ChargeControl>,
    schedule: Arc<Mutex<Schedule>>,
    tasks: Arc<Mutex<TaskSchedule>>,
    speedtest: Arc<Mutex<SpeedTest>>,
    ttl: Mutex<crate::ttl::TtlStore>,
    cpu_tune: Mutex<crate::cpu_tune::CpuTuneStore>,
    sms_forward: Arc<Mutex<Forwarder>>,
    hosts: Mutex<crate::hosts::Manager>,
}

struct DeviceSession {
    _token: String,
    _password_hash: String,
}

impl App {
    /// After an idle period, readers receive a fresh complete sample. This
    /// doesn't acquire a foreground lease for permanent telemetry subscribers.
    pub(crate) async fn ensure_u50_fresh(&self) {
        if crate::u50_ctl::get().is_none() {
            return;
        }
        let _refresh = self.inner.refresh_gate.lock().await;
        let age = self
            .inner
            .refreshed_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed();
        let interval = Duration::from_millis(self.inner.interval_ms.load(Ordering::Relaxed));
        if age >= interval {
            self.refresh_snapshot_locked().await;
        }
    }

    async fn power_battery(&self) -> Option<Value> {
        if let Some(ctl) = crate::u50_ctl::get() {
            if let Some(battery) = crate::u50_sys::power_battery() {
                return Some(battery);
            }
            // Older firmware may expose its percentage only through cfg.
            // Retain the previous cfg + power-supply contract in that case,
            // still without a full radio/network/system sample.
            let mut sample = ctl.background_snapshot().await.ok()?;
            let mut battery = sample.fields.remove("battery")?.as_object()?.clone();
            for (key, value) in crate::u50_sys::battery_extra() {
                battery.entry(key).or_insert(value);
            }
            Some(Value::Object(battery))
        } else {
            self.inner
                .snapshot
                .read()
                .await
                .fields
                .get("battery")
                .cloned()
        }
    }

    async fn recovery_snapshot(&self) -> Option<Snapshot> {
        if let Some(ctl) = crate::u50_ctl::get() {
            ctl.background_snapshot().await.ok()
        } else {
            Some(self.inner.snapshot.read().await.clone())
        }
    }

    pub(crate) async fn panel_hosts_status(&self) -> Value {
        self.inner.hosts.lock().await.status()
    }
    pub(crate) async fn panel_hosts_action(
        &self,
        action: &str,
        params: Value,
    ) -> Result<String, &'static str> {
        self.inner.hosts.lock().await.action(action, params).await
    }
    async fn record(&self, category: &str, action: &str, result: &str, reason: &str, task: &str) {
        self.inner
            .activity
            .lock()
            .await
            .push(category, action, result, reason, task);
    }
    async fn record_delivery(&self, action: &str, result: &Result<(), String>) {
        self.record(
            "notification",
            action,
            if result.is_ok() { "success" } else { "failed" },
            if result.is_ok() {
                ""
            } else {
                sms_forward::delivery_result_code(result)
            },
            "",
        )
        .await;
    }
    /// Buffered history entries reach flash together, on a fixed interval.
    fn spawn_activity_flush(&self) {
        let app = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(crate::activity::flush_interval());
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await;
            loop {
                tick.tick().await;
                app.inner.activity.lock().await.flush();
            }
        });
    }
    fn spawn_recovery(&self) {
        let app = self.clone();
        tokio::spawn(async move {
            let mut last_probe: Option<bool> = None;
            loop {
                let interval = app.inner.recovery.lock().await.config().interval_seconds;
                tokio::time::sleep(Duration::from_secs(interval)).await;
                let (generation, probe_urls) = {
                    let mut r = app.inner.recovery.lock().await;
                    if !r.may_probe(crate::activity::now()) {
                        continue;
                    }
                    (r.generation, r.config().probe_urls)
                };
                let snapshot = app.recovery_snapshot().await;
                if !snapshot
                    .as_ref()
                    .is_some_and(|s| crate::network_recovery::eligible(s, crate::activity::now()))
                {
                    app.inner.recovery.lock().await.hold();
                    continue;
                }
                let online = crate::network_recovery::probe(&probe_urls).await;
                // Only visible at the detailed level; a change, not every round.
                if last_probe.replace(online) != Some(online) {
                    app.record(
                        "recovery",
                        "probe",
                        if online { "success" } else { "failed" },
                        if online { "" } else { "unreachable" },
                        "",
                    )
                    .await;
                }
                if !app
                    .recovery_snapshot()
                    .await
                    .as_ref()
                    .is_some_and(|s| crate::network_recovery::eligible(s, crate::activity::now()))
                {
                    app.inner.recovery.lock().await.hold();
                    continue;
                }
                let (plan, recovered) = {
                    let mut r = app.inner.recovery.lock().await;
                    if r.generation != generation {
                        continue;
                    }
                    let recovered = online
                        && matches!(
                            r.status,
                            "offline" | "cooldown" | "redialing" | "limit_reached"
                        );
                    (r.observe(online, crate::activity::now()), recovered)
                };
                if recovered {
                    app.record("recovery", "online", "success", "", "").await;
                }
                let Some(plan) = plan else {
                    continue;
                };
                let action = if plan.reboot { "reboot" } else { "redial" };
                app.record("recovery", action, "requested", "", "").await;
                let mut success = false;
                if plan.reboot {
                    success = matches!(
                        tokio::time::timeout(
                            Duration::from_secs(20),
                            crate::control::execute_recovery("device.reboot", plan)
                        )
                        .await,
                        Ok(crate::control::Outcome::Ok(_))
                    );
                } else {
                    // Connect even when disconnect fails: the bearer may already be down.
                    let _ = tokio::time::timeout(
                        Duration::from_secs(20),
                        crate::control::execute_recovery("cellular.disconnect", plan),
                    )
                    .await;
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    if app.inner.recovery.lock().await.allows(plan) {
                        success = matches!(
                            tokio::time::timeout(
                                Duration::from_secs(30),
                                crate::control::execute_recovery("cellular.connect", plan)
                            )
                            .await,
                            Ok(crate::control::Outcome::Ok(_))
                        );
                    }
                }
                // Accepted control is not proof that internet connectivity is restored.
                app.record(
                    "recovery",
                    action,
                    if success { "requested" } else { "failed" },
                    if success {
                        "awaiting_probe"
                    } else {
                        "execution_failed"
                    },
                    "",
                )
                .await;
            }
        });
    }
    pub(crate) fn cloud_panel_state(&self) -> watch::Receiver<Snapshot> {
        self.inner.tx.subscribe()
    }

    pub(crate) fn cloud_panel_history(&self) -> watch::Receiver<Vec<Usage>> {
        self.inner.history_tx.subscribe()
    }

    pub(crate) fn cloud_panel_schedule(&self) -> Arc<Mutex<Schedule>> {
        self.inner.schedule.clone()
    }

    pub(crate) fn cloud_panel_speedtest(&self) -> Arc<Mutex<SpeedTest>> {
        self.inner.speedtest.clone()
    }

    pub(crate) async fn panel_task_status(&self) -> Value {
        self.inner.tasks.lock().await.status()
    }

    pub(crate) async fn panel_task_upsert(&self, input: TaskInput) -> Result<Value, String> {
        if input.action == "device.reboot" {
            let plan = self.inner.schedule.lock().await.status();
            if reboot_schedule::oem_conflict().await
                || plan["enabled"] == true && plan["time"] == input.time
            {
                return Err("reboot_schedule_conflict".into());
            }
        }
        self.inner.tasks.lock().await.upsert(input)
    }

    pub(crate) async fn panel_task_remove(&self, id: &str) -> Result<Value, String> {
        self.inner.tasks.lock().await.remove(id)
    }

    pub(crate) async fn panel_sms_forward_status(&self) -> Value {
        let battery = self.power_battery().await;
        let mut status = self.inner.sms_forward.lock().await.status();
        if let Some(fields) = status.as_object_mut() {
            fields.insert(
                "power_supported".into(),
                json!(sms_forward::power_state(battery.as_ref()).is_some()),
            );
        }
        status
    }

    pub(crate) async fn panel_sms_forward_update(
        &self,
        input: SmsForwardUpdate,
    ) -> Result<Value, String> {
        let battery = self.power_battery().await;
        let mut manager = self.inner.sms_forward.lock().await;
        let baseline = if manager.requires_baseline(&input) {
            Some(sms_forward::fresh_baseline().await?)
        } else {
            None
        };
        let mut status = manager.update(input, baseline.as_ref(), battery.as_ref())?;
        if let Some(fields) = status.as_object_mut() {
            fields.insert(
                "power_supported".into(),
                json!(sms_forward::power_state(battery.as_ref()).is_some()),
            );
        }
        Ok(status)
    }

    pub(crate) async fn panel_sms_forward_test(&self) -> Result<Value, String> {
        if crate::u50_ctl::get().is_some() {
            self.refresh_snapshot().await;
        }
        let device_snapshot = self.inner.snapshot.read().await.clone();
        let battery = self.power_battery().await;
        let time_origin = self.inner.cloud.read().await.panel_config()["platform_url"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut manager = self.inner.sms_forward.lock().await;
        let mut details = manager.delivery();
        details.attach_device_info(&device_snapshot);
        let test_message = sms_forward::Message::test();
        if let Err(error) = manager.reserve_sms(&test_message) {
            manager.mark_delivery(&Err(error.clone()));
            self.record_delivery("test", &Err(error.clone())).await;
            return Err(error);
        }
        let result = sms_forward::deliver(&details, &time_origin, &test_message).await;
        manager.mark_delivery(&result);
        self.record_delivery("test", &result).await;
        let mut status = manager.status();
        if let Some(fields) = status.as_object_mut() {
            fields.insert(
                "power_supported".into(),
                json!(sms_forward::power_state(battery.as_ref()).is_some()),
            );
        }
        result.map(|()| status)
    }

    pub(crate) async fn panel_neighbor_set(&self, enabled: bool) -> Result<Value, String> {
        let mut neighbor = self.inner.neighbor.lock().await;
        if enabled && neighbor.status()["collector_supported"] != true {
            return Err("neighbor_dependency_missing".into());
        }
        neighbor.set_enabled(enabled).await
    }

    async fn scheduled_device_info_forward(&self) -> Result<(), String> {
        if crate::u50_ctl::get().is_some() {
            self.refresh_snapshot().await;
        }
        let device_snapshot = self.inner.snapshot.read().await.clone();
        let time_origin = self.inner.cloud.read().await.panel_config()["platform_url"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut manager = self.inner.sms_forward.lock().await;
        if !manager.device_info_enabled() {
            return Err("forward_disabled".into());
        }
        let mut details = manager.delivery();
        details.force_device_info(&device_snapshot);
        let message = sms_forward::Message::device_info();
        if let Err(error) = manager.reserve_sms(&message) {
            manager.mark_delivery(&Err(error.clone()));
            self.record_delivery("device_info", &Err(error.clone()))
                .await;
            return Err(error);
        }
        let result = sms_forward::deliver(&details, &time_origin, &message).await;
        manager.mark_delivery(&result);
        self.record_delivery("device_info", &result).await;
        result
    }

    pub(crate) async fn cloud_panel_config(&self) -> Value {
        let mut view = self.inner.cloud.read().await.panel_config();
        if let Some(fields) = view.as_object_mut() {
            fields.insert(
                "webshell_available".into(),
                json!(self.cloud_webshell_available()),
            );
        }
        view
    }

    pub(crate) async fn cloud_panel_save_features(
        &self,
        input: RemoteFeatures,
    ) -> Result<Value, String> {
        let (mut view, changed) = self.inner.cloud.write().await.save_remote_features(input)?;
        if let Some(fields) = view.as_object_mut() {
            fields.insert(
                "webshell_available".into(),
                json!(self.cloud_webshell_available()),
            );
        }
        if changed {
            let app = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(750)).await;
                app.inner.cloud.read().await.activate_saved_features();
            });
        }
        Ok(view)
    }

    pub(crate) fn cloud_webshell_available(&self) -> bool {
        self.inner.webshell.enabled()
    }

    pub(crate) fn cloud_webshell_slot(
        &self,
    ) -> Result<tokio::sync::OwnedSemaphorePermit, &'static str> {
        if !self.cloud_webshell_available() {
            return Err("webshell_disabled");
        }
        self.inner
            .webshell
            .try_acquire()
            .ok_or("webshell_session_limit")
    }

    pub(crate) fn cloud_webshell(&self) -> WebShell {
        self.inner.webshell.clone()
    }
    pub async fn new(
        data_dir: PathBuf,
        interval: Duration,
        token: Option<String>,
        neighbor_enabled: bool,
        webshell_enabled: bool,
    ) -> Result<Self> {
        crate::cooling::tick().await;
        crate::extra_wifi::tick().await;
        let mut initial = state::collect(interval.as_millis() as u64).await;
        crate::traffic_limit::init(&data_dir);
        let _ = crate::traffic_limit::evaluate_and_enrich(&mut initial);
        let mut neighbor = NeighborManager::new(neighbor_enabled);
        neighbor
            .tick(initial.fields.get("net").unwrap_or(&Value::Null))
            .await;
        initial.fields.insert("neighbor".into(), neighbor.status());
        let mut schedule = Schedule::load(&data_dir);
        schedule.set_environment(
            reboot_schedule::local_clock(),
            reboot_schedule::oem_conflict().await,
        );
        initial
            .fields
            .insert("reboot_schedule".into(), schedule.status());
        let speedtest = SpeedTest::new();
        initial
            .fields
            .insert("speedtest".into(), speedtest.status());
        let activity = Arc::new(Mutex::new(crate::activity::Journal::load(&data_dir)));
        crate::activity::install(&activity);
        let recovery = Arc::new(Mutex::new(crate::network_recovery::Recovery::load(
            &data_dir,
        )));
        crate::network_recovery::install(&recovery);
        let tasks = TaskSchedule::load(&data_dir);
        let sms_forward = Forwarder::load(&data_dir);
        let mut history = History::load(&data_dir);
        history.record(&initial);
        let (history_tx, _) = watch::channel(history.days());
        let mut battery_history = BatteryHistory::load(&data_dir);
        let init_live = crate::battery_history::read_live();
        if init_live.present {
            battery_history.tick_with_snapshot(init_live.t, init_live.clone());
        }
        let mut charge_control = ChargeControl::load(&data_dir);
        if init_live.present {
            let _ = charge_control.reconcile(&init_live, false);
        }
        let (tx, _) = watch::channel(initial.clone());
        let mut ota =
            Ota::load_with(&data_dir, crate::u50_ctl::ota_profile()).map_err(anyhow::Error::msg)?;
        // The installer restarts datad into the new build; read its result now
        // rather than a minute later.
        ota.reconcile_install_result();
        let ota_view = ota.subscribe();
        let _ = crate::u50_sys::ensure_u50_cache_wipe_guard_on_boot(&data_dir);
        crate::u50_sys::apply_u50_runtime_stability_guards();
        let app = Self {
            inner: Arc::new(Inner {
                snapshot: RwLock::new(initial),
                tx,
                interval_ms: AtomicU64::new(interval.as_millis() as u64),
                refresh_gate: Mutex::new(()),
                refreshed_at: std::sync::Mutex::new(std::time::Instant::now()),
                cloud: RwLock::new(Cloud::load(&data_dir)),
                ota: Mutex::new(ota),
                ota_view,
                neighbor: Mutex::new(neighbor),
                identity: crate::identity::Identity::new(&data_dir),
                efs: crate::efs::Efs::new(&data_dir),
                static_leases: Mutex::new(crate::static_leases::Store::load(&data_dir)),
                adblock: Mutex::new(crate::adblock::Store::load(&data_dir)),
                powerbank: Mutex::new(crate::u50_powerbank::Store::load(&data_dir)),
                ui_theme: Mutex::new(crate::ui_theme::Store::load(&data_dir)),
                wifi_repeater: Arc::new(std::sync::Mutex::new(
                    crate::wifi_repeater::Store::load(&data_dir),
                )),
                cat_keeper: Arc::new(std::sync::Mutex::new(
                    crate::cat_keeper::Store::load(&data_dir),
                )),
                cat_download: Arc::new(std::sync::Mutex::new(
                    crate::cat_keeper::DownloadState::default(),
                )),
                hosts: Mutex::new(crate::hosts::Manager::new(&data_dir)),
                ttl: Mutex::new(crate::ttl::TtlStore::load(&data_dir)),
                cpu_tune: Mutex::new(crate::cpu_tune::CpuTuneStore::load(&data_dir)),
                _data_dir: data_dir,
                token,
                sessions: Mutex::new(Sessions::default()),
                device_session: Mutex::new(None),
                sse_slots: Arc::new(Semaphore::new(16)),
                signal_slots: Arc::new(Semaphore::new(4)),
                webshell: WebShell::new(webshell_enabled),
                activity: activity.clone(),
                recovery,
                history: Mutex::new(history),
                history_tx,
                battery_history: Mutex::new(battery_history),
                charge_control: Mutex::new(charge_control),
                schedule: Arc::new(Mutex::new(schedule)),
                tasks: Arc::new(Mutex::new(tasks)),
                speedtest: Arc::new(Mutex::new(speedtest)),
                sms_forward: Arc::new(Mutex::new(sms_forward)),
            }),
        };
        app.inner
            .cloud
            .read()
            .await
            .start(app.inner.tx.subscribe(), app.clone());
        app.spawn_recovery();
        app.spawn_activity_flush();
        // Re-apply once after late-starting boot services (`wlan0`, second `qrtr_rx`) are up.
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let _ = tokio::task::spawn_blocking(crate::u50_sys::apply_u50_runtime_stability_guards)
                .await;
        });
        {
            let lan_now = lan_view(&app).await;
            let subnet = crate::static_leases::LanSubnet::from_lan_view(&lan_now);
            let mut leases = app.inner.static_leases.lock().await;
            if !leases.is_empty() {
                let _ = leases.apply_runtime(subnet);
            }
        }
        {
            let mut ab = app.inner.adblock.lock().await;
            if ab.is_enabled() {
                let _ = ab.apply_runtime();
            }
        }
        {
            let mut pb = app.inner.powerbank.lock().await;
            let _ = pb.apply_on_boot();
        }
        {
            let mut ttl = app.inner.ttl.lock().await;
            let _ = ttl.apply_runtime();
        }
        {
            let cpu = app.inner.cpu_tune.lock().await;
            cpu.apply_on_boot();
        }
        {
            let rep = app.inner.wifi_repeater.clone();
            tokio::task::spawn_blocking(move || {
                if let Ok(mut guard) = rep.lock() {
                    guard.apply_on_boot();
                }
            });
        }
        {
            let cat = app.inner.cat_keeper.clone();
            tokio::spawn(async move {
                let restore = tokio::task::spawn_blocking(move || {
                    let mut guard = cat.lock().ok()?;
                    guard.apply_on_boot();
                    if guard.running_pid().is_some() {
                        let (url, secret) = guard.controller_endpoint();
                        let groups = guard.selected_groups();
                        Some((url, secret, groups))
                    } else {
                        None
                    }
                })
                .await
                .ok()
                .flatten();
                if let Some((url, secret, groups)) = restore {
                    crate::cat_keeper::restore_selected_groups(&url, &secret, &groups).await;
                }
            });
        }
        app.spawn_adblock_reconcile();
        app.spawn_wifi_repeater_reconcile();
        app.spawn_cat_keeper_reconcile();
        app.spawn_sampler();
        app.spawn_battery_history();
        app.spawn_ota();
        Ok(app)
    }
    pub async fn snapshot(&self) -> Snapshot {
        self.inner.snapshot.read().await.clone()
    }
    fn spawn_sampler(&self) {
        let app = self.clone();
        tokio::spawn(async move {
            let mut last_history = std::time::Instant::now();
            loop {
                let interval = Duration::from_millis(app.inner.interval_ms.load(Ordering::Relaxed));
                if let Some(ctl) = crate::u50_ctl::get() {
                    ctl.wait_for_sample(interval).await;
                    if ctl.viewing() {
                        app.refresh_snapshot().await;
                        if last_history.elapsed() >= Duration::from_secs(300) {
                            last_history = std::time::Instant::now();
                        }
                    } else if last_history.elapsed() >= Duration::from_secs(300) {
                        // History needs daily counters every five minutes, not
                        // a fabricated full snapshot containing stale radio data.
                        if let Ok(snapshot) = ctl.background_snapshot().await {
                            let mut history = app.inner.history.lock().await;
                            if history.record(&snapshot) {
                                app.inner.history_tx.send_replace(history.days());
                            }
                            last_history = std::time::Instant::now();
                        }
                    }
                } else {
                    tokio::time::sleep(interval).await;
                    app.refresh_snapshot().await;
                }
            }
        });
    }
    fn spawn_adblock_reconcile(&self) {
        let app = self.clone();
        tokio::spawn(async move {
            loop {
                let delay = {
                    let ab = app.inner.adblock.lock().await;
                    if ab.is_enabled() && !ab.is_runtime_ready() {
                        // Fast 5s polling during cold boot until OEM brings up dnsmasq/bridge0.
                        Duration::from_secs(5)
                    } else {
                        Duration::from_secs(30)
                    }
                };
                tokio::time::sleep(delay).await;
                {
                    let mut ab = app.inner.adblock.lock().await;
                    if ab.is_enabled() {
                        ab.reconcile_runtime();
                    }
                }
                let needs_leases = { app.inner.static_leases.lock().await.needs_reconcile() };
                if needs_leases {
                    let lan_now = lan_view(&app).await;
                    let subnet = crate::static_leases::LanSubnet::from_lan_view(&lan_now);
                    let mut leases = app.inner.static_leases.lock().await;
                    leases.reconcile_runtime(subnet);
                }
                {
                    let mut ttl = app.inner.ttl.lock().await;
                    if ttl.is_enabled() {
                        ttl.reconcile_runtime();
                    }
                }
            }
        });
    }
    fn spawn_wifi_repeater_reconcile(&self) {
        let rep = self.inner.wifi_repeater.clone();
        tokio::spawn(async move {
            loop {
                let (enabled, steady) = rep
                    .lock()
                    .map(|g| (g.is_enabled(), g.is_routing_active()))
                    .unwrap_or((false, false));
                let delay = if !enabled {
                    Duration::from_secs(15)
                } else if steady {
                    Duration::from_secs(15)
                } else {
                    Duration::from_secs(6)
                };
                tokio::time::sleep(delay).await;
                let enabled = rep.lock().map(|g| g.is_enabled()).unwrap_or(false);
                if !enabled {
                    continue;
                }
                let rep_bg = rep.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Ok(mut guard) = rep_bg.lock() {
                        guard.reconcile();
                    }
                })
                .await;
            }
        });
    }
    fn spawn_cat_keeper_reconcile(&self) {
        let cat = self.inner.cat_keeper.clone();
        tokio::spawn(async move {
            loop {
                let (enabled, steady) = cat
                    .lock()
                    .map(|mut g| (g.is_enabled(), g.running_pid().is_some()))
                    .unwrap_or((false, false));
                let delay = if !enabled || steady {
                    Duration::from_secs(30)
                } else {
                    Duration::from_secs(8)
                };
                tokio::time::sleep(delay).await;
                let enabled = cat.lock().map(|g| g.is_enabled()).unwrap_or(false);
                if !enabled {
                    continue;
                }
                let cat_bg = cat.clone();
                let restore = tokio::task::spawn_blocking(move || {
                    let mut guard = cat_bg.lock().ok()?;
                    if guard.reconcile() {
                        let (url, secret) = guard.controller_endpoint();
                        let groups = guard.selected_groups();
                        Some((url, secret, groups))
                    } else {
                        None
                    }
                })
                .await
                .ok()
                .flatten();
                if let Some((url, secret, groups)) = restore {
                    crate::cat_keeper::restore_selected_groups(&url, &secret, &groups).await;
                }
            }
        });
    }
    fn spawn_battery_history(&self) {
        let app = self.clone();
        tokio::spawn(async move {
            let mut ticks = tokio::time::interval(Duration::from_secs(30));
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            ticks.tick().await; // initial sample already recorded in App::new
            loop {
                ticks.tick().await;
                let live = tokio::task::spawn_blocking(crate::battery_history::read_live)
                    .await
                    .unwrap_or_default();
                if live.present {
                    let _ = app
                        .inner
                        .charge_control
                        .lock()
                        .await
                        .reconcile(&live, false);
                    app.inner
                        .battery_history
                        .lock()
                        .await
                        .tick_with_snapshot(live.t, live);
                }
            }
        });
    }
    pub fn spawn_reboot_schedule(&self) {
        let app = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let mut ticks = tokio::time::interval(Duration::from_secs(10));
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticks.tick().await;
                let clock = reboot_schedule::local_clock();
                let conflict = reboot_schedule::oem_conflict().await;
                let due = app.inner.schedule.lock().await.observe(clock, conflict);
                if due {
                    app.record("task", "device.reboot", "requested", "", "定时重启")
                        .await;
                    if !matches!(
                        crate::control::execute("device.reboot", &json!({})).await,
                        crate::control::Outcome::Ok(_)
                    ) {
                        app.inner.schedule.lock().await.reboot_failed();
                        app.record(
                            "task",
                            "device.reboot",
                            "failed",
                            "execution_failed",
                            "定时重启",
                        )
                        .await;
                    }
                }
            }
        });
    }

    pub fn spawn_task_schedule(&self) {
        let app = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let mut ticks = tokio::time::interval(Duration::from_secs(10));
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticks.tick().await;
                let Some(clock) = reboot_schedule::local_clock() else {
                    continue;
                };
                // Drain this minute's tasks sequentially without a ten-second gap
                // between each one. Otherwise a full 16-task minute loses jobs.
                for _ in 0..crate::task_schedule::MAX_TASKS {
                    let Some(task) = app.inner.tasks.lock().await.observe(Some(&clock)) else {
                        break;
                    };
                    if task.action == "device.reboot" {
                        let plan = app.inner.schedule.lock().await.status();
                        if reboot_schedule::oem_conflict().await
                            || plan["enabled"] == true && plan["time"] == task.time
                        {
                            app.inner
                                .tasks
                                .lock()
                                .await
                                .finish(&task.id, &clock.date, false);
                            app.record(
                                "task",
                                &task.action,
                                "skipped",
                                "reboot_schedule_conflict",
                                &task.id,
                            )
                            .await;
                            continue;
                        }
                    }
                    app.record("task", &task.action, "requested", "", &task.id)
                        .await;
                    let result: Result<(), &str> = if task.action == "sms.forward.device_info" {
                        match tokio::time::timeout(
                            Duration::from_secs(50),
                            app.scheduled_device_info_forward(),
                        )
                        .await
                        {
                            Ok(Ok(())) => Ok(()),
                            Ok(Err(e)) if e == "forward_disabled" => Err("forward_disabled"),
                            Ok(Err(e)) => Err(sms_forward::delivery_result_code(&Err(e))),
                            Err(_) => Err("execution_timeout"),
                        }
                    } else if task.action == "sms.send_scheduled" {
                        if let Some(params) =
                            crate::task_schedule::scheduled_sms_params(&task, &clock)
                        {
                            match app.inner.sms_forward.lock().await.reserve_scheduled_sms() {
                                Err(_) => Err("rate_limited"),
                                Ok(()) => match tokio::time::timeout(
                                    Duration::from_secs(50),
                                    crate::sms::send(&params),
                                )
                                .await
                                {
                                    Ok(Ok(_)) => Ok(()),
                                    Ok(Err(_)) => Err("execution_failed"),
                                    Err(_) => Err("execution_timeout"),
                                },
                            }
                        } else {
                            Err("invalid_parameters")
                        }
                    } else {
                        match tokio::time::timeout(
                            Duration::from_secs(20),
                            crate::control::execute(&task.action, &task.params),
                        )
                        .await
                        {
                            Ok(crate::control::Outcome::Ok(v)) if v["verified"] != false => Ok(()),
                            Ok(crate::control::Outcome::Invalid(_)) => Err("invalid_parameters"),
                            Ok(crate::control::Outcome::NotHandled) => Err("unsupported_action"),
                            Err(_) => Err("execution_timeout"),
                            _ => Err("execution_failed"),
                        }
                    };
                    let success = result.is_ok();
                    app.inner
                        .tasks
                        .lock()
                        .await
                        .finish(&task.id, &clock.date, success);
                    app.record(
                        "task",
                        &task.action,
                        if success { "success" } else { "failed" },
                        result.err().unwrap_or_default(),
                        &task.id,
                    )
                    .await;
                }
            }
        });
    }

    pub fn spawn_sms_forward(&self) {
        let app = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let mut ticks = tokio::time::interval(Duration::from_secs(15));
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticks.tick().await;
                let power_enabled = {
                    let status = app.inner.sms_forward.lock().await.status();
                    status["enabled"] == true && status["power_forward_enabled"] == true
                };
                let battery = if power_enabled {
                    app.power_battery().await
                } else {
                    None
                };
                let time_origin = app.inner.cloud.read().await.panel_config()["platform_url"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                {
                    let mut manager = app.inner.sms_forward.lock().await;
                    match manager.observe_power(battery.as_ref()) {
                        Ok(Some(message)) => {
                            if crate::u50_ctl::get().is_some() {
                                app.refresh_snapshot().await;
                            }
                            let device_snapshot = app.inner.snapshot.read().await.clone();
                            let mut details = manager.delivery();
                            details.attach_device_info(&device_snapshot);
                            let result = match manager.reserve_sms(&message) {
                                Ok(()) => {
                                    sms_forward::deliver(&details, &time_origin, &message).await
                                }
                                Err(error) => Err(error),
                            };
                            manager.mark_power_delivery(&result);
                            app.record_delivery("power", &result).await;
                        }
                        Ok(None) => {}
                        Err(error) => {
                            manager.mark_power_delivery(&Err(error.clone()));
                            app.record_delivery("power", &Err(error)).await;
                        }
                    }
                }
                if app.inner.sms_forward.lock().await.status()["enabled"] != true {
                    continue;
                }
                let snapshot = match sms_forward::baseline().await {
                    Ok(snapshot) => snapshot,
                    Err(_) => {
                        app.inner.sms_forward.lock().await.mark_source_unavailable();
                        app.record_delivery("sms", &Err("source_unavailable".into()))
                            .await;
                        continue;
                    }
                };
                for _ in 0..4 {
                    let time_origin = app.inner.cloud.read().await.panel_config()["platform_url"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let mut manager = app.inner.sms_forward.lock().await;
                    let message = match manager.next(&snapshot) {
                        Ok(Some(message)) => message,
                        Ok(None) => break,
                        Err(error) => {
                            if error == "forward_storage_failed" {
                                manager.mark_storage_failed();
                            } else {
                                manager.mark_source_unavailable();
                            }
                            break;
                        }
                    };
                    let mut details = manager.delivery();
                    if crate::u50_ctl::get().is_some() {
                        app.refresh_snapshot().await;
                    }
                    let device_snapshot = app.inner.snapshot.read().await.clone();
                    details.attach_device_info(&device_snapshot);
                    if let Err(error) = manager.reserve_sms(&message) {
                        manager.mark_delivery(&Err(error.clone()));
                        app.record_delivery("sms", &Err(error)).await;
                        break;
                    }
                    let result = sms_forward::deliver(&details, &time_origin, &message).await;
                    manager.mark_delivery(&result);
                    app.record_delivery("sms", &result).await;
                }
            }
        });
    }
    fn spawn_ota(&self) {
        // Installation results are settled even with automatic updates off;
        // only the automatic checks and installs follow the switch.
        let auto = !crate::ota::auto_updates_disabled();
        let app = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(90)).await;
            loop {
                let snapshot = if auto {
                    serde_json::to_value(app.snapshot().await).unwrap_or(Value::Null)
                } else {
                    Value::Null
                };
                app.inner.ota.lock().await.tick(auto, &snapshot).await;
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        });
    }
    async fn refresh_snapshot(&self) {
        let _refresh = self.inner.refresh_gate.lock().await;
        self.refresh_snapshot_locked().await;
    }
    async fn refresh_snapshot_locked(&self) {
        crate::cooling::tick().await;
        crate::extra_wifi::tick().await;
        let mut next = state::collect(self.inner.interval_ms.load(Ordering::Relaxed)).await;
        let limit_eval = crate::traffic_limit::evaluate_and_enrich(&mut next);
        if limit_eval.should_disconnect {
            let app = self.clone();
            tokio::spawn(async move {
                let res = crate::control::execute("cellular.set", &json!({"enabled": 0})).await;
                let ok = matches!(res, crate::control::Outcome::Ok(_));
                let reason = if ok {
                    limit_eval.disconnect_reason
                } else {
                    "流量已达限额，尝试自动断开移动数据失败"
                };
                app.inner.activity.lock().await.push(
                    "traffic",
                    "limit_disconnect",
                    if ok { "ok" } else { "failed" },
                    reason,
                    "",
                );
            });
        }
        next.fields.insert(
            "reboot_schedule".into(),
            self.inner.schedule.lock().await.status(),
        );
        let mut speedtest = self.inner.speedtest.lock().await;
        speedtest.refresh_availability();
        next.fields.insert("speedtest".into(), speedtest.status());
        drop(speedtest);
        let mut history = self.inner.history.lock().await;
        if history.record(&next) {
            self.inner.history_tx.send_replace(history.days());
        }
        drop(history);
        if crate::u50_ctl::get().is_none() {
            let mut neighbor = self.inner.neighbor.lock().await;
            neighbor
                .tick(next.fields.get("net").unwrap_or(&Value::Null))
                .await;
            next.fields.insert("neighbor".into(), neighbor.status());
        }
        let mut old = self.inner.snapshot.write().await;
        let mut comparable = next.clone();
        comparable.ts = old.ts;
        if comparable != *old {
            *old = next.clone();
            let _ = self.inner.tx.send(next);
        } else {
            old.ts = next.ts;
        }
        *self
            .inner
            .refreshed_at
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = std::time::Instant::now();
    }
    pub async fn serve(
        self,
        addr: SocketAddr,
        require_auth: bool,
        open_auth_routes: bool,
        web_ui: bool,
    ) -> Result<()> {
        anyhow::ensure!(
            !web_ui || (require_auth && open_auth_routes),
            "Web UI requires an authenticated listener with login routes; use --lan-bind"
        );
        let mut router = Router::new()
            .route("/", get(index))
            .route("/healthz", get(health))
            .route("/version", get(version))
            .route("/state", get(snapshot))
            .route("/usb/status", get(usb_status))
            .route("/identity/public-key", get(identity_public_key))
            .route(
                "/identity/init",
                post(identity_init).layer(RequestBodyLimitLayer::new(2048)),
            )
            .route(
                "/identity/sign",
                post(identity_sign).layer(RequestBodyLimitLayer::new(2048)),
            )
            .route("/events", get(events))
            .route("/signal/stream", get(signal_stream))
            .route("/capabilities", get(capabilities))
            .route("/ubus", get(ubus_list))
            .route("/ubus/list", get(ubus_list))
            .route("/ubus/call", post(ubus_call))
            .route(
                "/control",
                post(control).layer(axum::extract::DefaultBodyLimit::max(6 * 1024 * 1024)),
            );
        router = router.merge(efs_router(self.clone()));
        router = router
            .route("/ota/app", get(ota_app_status))
            .route(
                "/ota/app/config",
                post(ota_app_config).layer(RequestBodyLimitLayer::new(8192)),
            )
            .route(
                "/ota/app/check",
                post(ota_app_check).layer(RequestBodyLimitLayer::new(256)),
            )
            .route(
                "/ota/app/install",
                post(ota_app_install).layer(RequestBodyLimitLayer::new(512)),
            )
            .route("/activity", get(activity_get))
            .route(
                "/network/recovery/check",
                post(recovery_check).layer(RequestBodyLimitLayer::new(256)),
            )
            .route(
                "/activity/clear",
                post(activity_clear).layer(RequestBodyLimitLayer::new(256)),
            )
            .route(
                "/activity/level",
                post(activity_level).layer(RequestBodyLimitLayer::new(256)),
            )
            .route(
                "/network/recovery",
                get(recovery_get)
                    .post(recovery_put)
                    .layer(RequestBodyLimitLayer::new(2048)),
            )
            .route(
                "/network/recovery/resume",
                post(recovery_resume).layer(RequestBodyLimitLayer::new(256)),
            )
            .route("/traffic/history", get(traffic_history_get))
            .route("/battery/history", get(battery_history_get))
            .route("/battery/charge-control", get(battery_charge_control_get))
            .route(
                "/lan",
                get(lan_get)
                    .post(lan_put)
                    .layer(RequestBodyLimitLayer::new(2048)),
            )
            .route(
                "/lan/mtu",
                post(lan_mtu_put).layer(RequestBodyLimitLayer::new(256)),
            )
            .route(
                "/lan/static-leases",
                get(lan_static_leases_get)
                    .post(lan_static_leases_put)
                    .layer(RequestBodyLimitLayer::new(1024)),
            )
            .route(
                "/lan/static-leases/remove",
                post(lan_static_leases_remove).layer(RequestBodyLimitLayer::new(512)),
            )
            .route("/adblock", get(adblock_get))
            .route(
                "/adblock/config",
                post(adblock_config_post).layer(RequestBodyLimitLayer::new(320 * 1024)),
            )
            .route(
                "/adblock/subscriptions/refresh",
                post(adblock_subs_refresh_post).layer(RequestBodyLimitLayer::new(1024)),
            )
            .route(
                "/adblock/test",
                post(adblock_test_post).layer(RequestBodyLimitLayer::new(1024)),
            )
            .route("/powerbank", get(powerbank_get))
            .route(
                "/powerbank/config",
                post(powerbank_config_post).layer(RequestBodyLimitLayer::new(1024)),
            )
            .route(
                "/ui-theme",
                get(ui_theme_get)
                    .post(ui_theme_post)
                    .layer(RequestBodyLimitLayer::new(16 * 1024)),
            )
            .route("/wifi-repeater", get(wifi_repeater_get))
            .route(
                "/wifi-repeater/scan",
                post(wifi_repeater_scan_post).layer(RequestBodyLimitLayer::new(512)),
            )
            .route(
                "/wifi-repeater/config",
                post(wifi_repeater_config_post).layer(RequestBodyLimitLayer::new(8192)),
            )
            .route(
                "/wifi-repeater/disconnect",
                post(wifi_repeater_disconnect_post).layer(RequestBodyLimitLayer::new(512)),
            )
            .route(
                "/wifi-repeater/saved/delete",
                post(wifi_repeater_saved_delete_post).layer(RequestBodyLimitLayer::new(1024)),
            )
            .route("/cat", get(cat_status_get))
            .route(
                "/cat/config",
                post(cat_config_post).layer(RequestBodyLimitLayer::new(16 * 1024)),
            )
            .route(
                "/cat/restart",
                post(cat_restart_post).layer(RequestBodyLimitLayer::new(512)),
            )
            .route(
                "/cat/core/fetch",
                post(cat_core_fetch_post).layer(RequestBodyLimitLayer::new(4096)),
            )
            .route(
                "/cat/core/install-preset",
                post(cat_core_install_preset_post).layer(RequestBodyLimitLayer::new(1024)),
            )
            .route(
                "/cat/core/preset-url",
                post(cat_core_preset_url_post).layer(RequestBodyLimitLayer::new(1024)),
            )
            .route(
                "/cat/core/remove",
                post(cat_core_remove_post).layer(RequestBodyLimitLayer::new(512)),
            )
            .route(
                "/cat/subscription/fetch",
                post(cat_subscription_fetch_post).layer(RequestBodyLimitLayer::new(4096)),
            )
            .route("/cat/yaml", get(cat_yaml_get))
            .route(
                "/cat/data/fetch",
                post(cat_data_fetch_post).layer(RequestBodyLimitLayer::new(4096)),
            )
            .route(
                "/cat/data/install-preset",
                post(cat_data_install_preset_post).layer(RequestBodyLimitLayer::new(1024)),
            )
            .route(
                "/cat/data/preset-url",
                post(cat_data_preset_url_post).layer(RequestBodyLimitLayer::new(1024)),
            )
            .route(
                "/cat/data/install-lite-pack",
                post(cat_data_install_lite_pack_post).layer(RequestBodyLimitLayer::new(512)),
            )
            .route(
                "/cat/data/delete",
                post(cat_data_delete_post).layer(RequestBodyLimitLayer::new(1024)),
            )
            .route("/cat/proxies", get(cat_proxies_get))
            .route(
                "/cat/proxies/select",
                post(cat_proxies_select_post).layer(RequestBodyLimitLayer::new(2048)),
            )
            .route(
                "/cat/proxies/delay",
                post(cat_proxies_delay_post).layer(RequestBodyLimitLayer::new(2048)),
            )
            .route(
                "/cat/mode",
                post(cat_mode_post).layer(RequestBodyLimitLayer::new(512)),
            )
            .route("/cat/logs", get(cat_logs_get))
            .route("/backup/status", get(backup_status_get))
            .route(
                "/backup/export",
                post(backup_export_post).layer(RequestBodyLimitLayer::new(2048)),
            )
            .route(
                "/backup/reset",
                post(backup_reset_post).layer(RequestBodyLimitLayer::new(2048)),
            )
            .route(
                "/tasks",
                get(tasks_get)
                    .post(tasks_put)
                    .layer(RequestBodyLimitLayer::new(4096)),
            )
            .route(
                "/tasks/remove",
                post(tasks_remove).layer(RequestBodyLimitLayer::new(1024)),
            )
            .route(
                "/sms/forward/config",
                get(sms_forward_config_get)
                    .post(sms_forward_config_post)
                    .layer(RequestBodyLimitLayer::new(32 * 1024)),
            )
            .route("/sms/forward/status", get(sms_forward_status_get))
            .route(
                "/sms/forward/test",
                post(sms_forward_test_post).layer(RequestBodyLimitLayer::new(1024)),
            )
            .route("/webshell/status", get(webshell_status))
            .route("/webshell", get(webshell_upgrade))
            .route(
                "/cloud/app/config",
                get(cloud_app_config_get)
                    .post(cloud_app_config_post)
                    .layer(RequestBodyLimitLayer::new(64 * 1024)),
            )
            .route("/cloud/app/status", get(cloud_app_status))
            .route(
                "/cloud/app/quick-connect",
                post(cloud_app_quick_connect).layer(RequestBodyLimitLayer::new(4096)),
            )
            .route(
                "/ttl",
                get(ttl_get)
                    .post(ttl_post)
                    .layer(RequestBodyLimitLayer::new(4096)),
            )
            .route(
                "/cpu-tune",
                get(cpu_tune_get)
                    .post(cpu_tune_post)
                    .layer(RequestBodyLimitLayer::new(8192)),
            )
            .route(
                "/cpu-tune/reset",
                post(cpu_tune_reset_post).layer(RequestBodyLimitLayer::new(512)),
            )
            .route("/auth/password", post(auth_change_password))
            .route("/auth/password/reset", post(auth_reset_password));
        if !require_auth {
            router = router
                .route(
                    "/cloud/config",
                    get(cloud_config_get).post(cloud_config_post),
                )
                .route(
                    "/cloud/quick-connect",
                    post(cloud_quick_connect).layer(RequestBodyLimitLayer::new(4096)),
                )
                .route("/cloud/status", get(cloud_status));
            router = router
                .route("/ota/config", get(ota_config_get).post(ota_config_post))
                .route("/ota/status", get(ota_status))
                .route("/ota/check", post(ota_check))
                .route("/ota/update", post(ota_update));
        }
        if open_auth_routes {
            router = router
                .route("/auth/login", post(auth_login))
                .route("/auth/exchange", post(auth_exchange));
        }
        if require_auth {
            router = router.layer(middleware::from_fn_with_state(self.clone(), authenticate));
        }
        // Apply the 1 MiB default body limit to standard routes, then merge the
        // dedicated 3 MiB wallpaper endpoint (with its own auth & size guard) so
        // uploaded wallpapers persist cleanly on the device without relaxing other routes.
        router = router.layer(RequestBodyLimitLayer::new(1024 * 1024));
        let mut wallpaper_router = Router::new()
            .route(
                "/ui-theme/wallpaper",
                get(ui_theme_wallpaper_get).post(ui_theme_wallpaper_post),
            )
            .layer(axum::extract::DefaultBodyLimit::max(
                crate::ui_theme::MAX_WALLPAPER_BYTES,
            ))
            .layer(RequestBodyLimitLayer::new(
                crate::ui_theme::MAX_WALLPAPER_BYTES,
            ));
        if require_auth {
            wallpaper_router = wallpaper_router
                .layer(middleware::from_fn_with_state(self.clone(), authenticate));
        }
        router = router.merge(wallpaper_router);
        let mut cat_upload_router = Router::new()
            .route("/cat/core/upload", post(cat_core_upload_post))
            .route("/cat/yaml/upload", post(cat_yaml_upload_post))
            .route("/cat/data/upload/{name}", post(cat_data_upload_post))
            .layer(axum::extract::DefaultBodyLimit::max(
                crate::cat_keeper::MAX_CORE_UPLOAD_BYTES,
            ))
            .layer(RequestBodyLimitLayer::new(
                crate::cat_keeper::MAX_CORE_UPLOAD_BYTES,
            ));
        if require_auth {
            cat_upload_router = cat_upload_router
                .layer(middleware::from_fn_with_state(self.clone(), authenticate));
        }
        router = router.merge(cat_upload_router);
        let mut backup_upload_router = Router::new()
            .route("/backup/inspect", post(backup_inspect_post))
            .route("/backup/restore", post(backup_restore_post))
            .layer(axum::extract::DefaultBodyLimit::max(
                crate::config_backup::MAX_BACKUP_COMPRESSED_BYTES,
            ))
            .layer(RequestBodyLimitLayer::new(
                crate::config_backup::MAX_BACKUP_COMPRESSED_BYTES,
            ));
        if require_auth {
            backup_upload_router = backup_upload_router
                .layer(middleware::from_fn_with_state(self.clone(), authenticate));
        }
        router = router.merge(backup_upload_router);
        // Only the fixed public application shell is outside API authentication.
        // Data, modem operations and long-lived streams retain their existing guards.
        #[cfg(feature = "web-ui")]
        if web_ui {
            router = router.merge(crate::web_ui::routes());
        }
        if open_auth_routes {
            // Outside `authenticate` so a browser preflight (which carries no
            // token) is answered instead of rejected, inside the LAN filter so
            // off-LAN peers never receive CORS grants.
            router = router
                .layer(middleware::from_fn(lan_cors))
                .layer(middleware::from_fn(lan_source_filter));
        }
        let router = router.with_state(self.clone());
        let listener = TcpListener::bind(addr).await?;
        let shutdown_app = self.clone();
        let result = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            shutdown().await;
            // Long-lived SSE/DIAG responses may still be draining. Persist
            // history as soon as shutdown starts, before waiting for them.
            shutdown_app.inner.activity.lock().await.flush();
            shutdown_app.inner.battery_history.lock().await.flush_pending();
        })
        .await;
        self.inner.activity.lock().await.flush();
        self.inner.battery_history.lock().await.flush_pending();
        self.inner.neighbor.lock().await.shutdown().await;
        result?;
        Ok(())
    }
}

fn lan_source_allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ipv4_lan_source_allowed(ip),
        IpAddr::V6(ip) => {
            ip.to_ipv4_mapped().is_some_and(ipv4_lan_source_allowed)
                || ip.is_loopback()
                || (ip.segments()[0] & 0xfe00) == 0xfc00
                || (ip.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn ipv4_lan_source_allowed(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || (octets[0] == 100 && (octets[1] & 0xc0) == 64)
}

/// Browser pages (dashboards, the UFI page) reach the LAN listener from another
/// origin. Without CORS headers the browser blocks both `fetch` (its
/// `Authorization` header forces a preflight that used to get a 401) and
/// `EventSource`, so the token-authenticated HTTP/SSE API was unusable from any
/// web page. Only origins that are themselves on the local network are echoed
/// back: a page on the public Internet cannot use the victim's browser to reach
/// (or password-guess) `/auth/login` on a LAN router.
fn cors_origin_allowed(origin: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(origin) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || url.path() != "/"
        || url.query().is_some()
        || !url.username().is_empty()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return lan_source_allowed(ip);
    }
    let name = host.to_ascii_lowercase();
    !name.contains('.')
        || [".local", ".lan", ".home.arpa"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
}

async fn lan_cors(request: Request, next: Next) -> Response {
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .filter(|origin| cors_origin_allowed(origin))
        .and_then(|origin| HeaderValue::from_str(origin).ok());
    let Some(origin) = origin else {
        return next.run(request).await;
    };
    let private_network = request
        .headers()
        .get("access-control-request-private-network")
        .is_some_and(|value| value == "true");
    let mut response = if request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD)
    {
        let mut preflight = StatusCode::NO_CONTENT.into_response();
        let headers = preflight.headers_mut();
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, OPTIONS"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static(
                "authorization, content-type, x-auth-token, x-web-token, x-z-mode, x-z-tag",
            ),
        );
        headers.insert(
            header::ACCESS_CONTROL_MAX_AGE,
            HeaderValue::from_static("600"),
        );
        if private_network {
            headers.insert(
                "access-control-allow-private-network",
                HeaderValue::from_static("true"),
            );
        }
        preflight
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    headers.append(header::VARY, HeaderValue::from_static("Origin"));
    response
}

async fn lan_source_filter(request: Request, next: Next) -> Response {
    let allowed = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|ConnectInfo(peer)| lan_source_allowed(peer.ip()));
    if allowed {
        next.run(request).await
    } else {
        webshell_error(
            StatusCode::FORBIDDEN,
            "source_not_allowed",
            "LAN listener only accepts private network sources",
        )
    }
}

const WEBSHELL_PROTOCOL: &str = "datad-webshell-v1";
const WEBSHELL_AUTH_PROTOCOL_PREFIX: &str = "datad-auth.";

fn webshell_protocol_token(headers: &HeaderMap) -> Option<&str> {
    let protocols = headers.get("sec-websocket-protocol")?.to_str().ok()?;
    let mut supports_webshell = false;
    let mut token = None;
    for protocol in protocols.split(',').map(str::trim) {
        if protocol == WEBSHELL_PROTOCOL {
            supports_webshell = true;
        } else if let Some(value) = protocol.strip_prefix(WEBSHELL_AUTH_PROTOCOL_PREFIX)
            && !value.is_empty()
        {
            token = Some(value);
        }
    }
    supports_webshell.then_some(token).flatten()
}

async fn webshell_auth(app: &App, headers: &HeaderMap, allow_protocol: bool) -> bool {
    let bearer = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let legacy = headers
        .get("x-auth-token")
        .and_then(|value| value.to_str().ok());
    let protocol = allow_protocol
        .then(|| webshell_protocol_token(headers))
        .flatten();
    let Some(presented) = bearer.or(legacy).or(protocol) else {
        return false;
    };
    static_token_valid(app.inner.token.as_deref(), Some(presented))
        || app.inner.sessions.lock().await.validate(presented)
}

fn webshell_error(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(json!({"ok":false,"error":{"code":code,"message":message}})),
    )
        .into_response()
}

fn identity_result(result: Result<Value, crate::identity::Error>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => webshell_error(
            StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            error.code,
            error.message,
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentityInit {}

async fn identity_public_key(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return webshell_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        );
    }
    identity_result(app.inner.identity.public_key().await)
}
async fn identity_init(
    State(app): State<App>,
    headers: HeaderMap,
    body: Result<Json<IdentityInit>, JsonRejection>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return webshell_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        );
    }
    if body.is_err() {
        return webshell_error(
            StatusCode::BAD_REQUEST,
            "invalid_identity_request",
            "expected an empty JSON object",
        );
    }
    identity_result(app.inner.identity.initialize().await)
}
async fn identity_sign(
    State(app): State<App>,
    headers: HeaderMap,
    body: Result<Json<crate::identity::SignRequest>, JsonRejection>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return webshell_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        );
    }
    match body {
        Ok(Json(request)) => identity_result(app.inner.identity.sign(request).await),
        Err(_) => webshell_error(
            StatusCode::BAD_REQUEST,
            "invalid_identity_request",
            "expected purpose and challenge JSON fields",
        ),
    }
}

async fn webshell_status(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return webshell_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        );
    }
    if !app.inner.webshell.enabled() {
        return webshell_error(StatusCode::NOT_FOUND, "disabled", "WebShell is disabled");
    }
    Json(app.inner.webshell.status()).into_response()
}

async fn webshell_upgrade(
    State(app): State<App>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !webshell_auth(&app, &headers, true).await {
        return webshell_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        );
    }
    if !app.inner.webshell.enabled() {
        return webshell_error(StatusCode::NOT_FOUND, "disabled", "WebShell is disabled");
    }
    if !valid_websocket_key(&headers) {
        return webshell_error(
            StatusCode::BAD_REQUEST,
            "invalid_websocket_key",
            "Sec-WebSocket-Key must be canonical base64 for 16 bytes",
        );
    }
    let Some(permit) = app.inner.webshell.try_acquire() else {
        return webshell_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "session_limit",
            "too many WebShell sessions",
        );
    };
    let shell = app.inner.webshell.clone();
    ws.protocols([WEBSHELL_PROTOCOL])
        .read_buffer_size(crate::webshell::MAX_MESSAGE_SIZE)
        .write_buffer_size(8 * 1024)
        .max_write_buffer_size(64 * 1024)
        .max_message_size(crate::webshell::MAX_MESSAGE_SIZE)
        .max_frame_size(crate::webshell::MAX_MESSAGE_SIZE)
        .accept_unmasked_frames(false)
        .on_upgrade(move |socket| shell.serve(socket, permit))
        .into_response()
}

fn valid_websocket_key(headers: &HeaderMap) -> bool {
    let Some(value) = headers
        .get("sec-websocket-key")
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    BASE64
        .decode(value)
        .ok()
        .is_some_and(|decoded| decoded.len() == 16 && BASE64.encode(decoded) == value)
}

async fn authenticate(State(app): State<App>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if matches!(
        path,
        "/" | "/healthz" | "/auth/login" | "/auth/exchange" | "/webshell" | "/webshell/status"
    ) || (*request.method() == Method::GET
        && matches!(path, "/ui-theme" | "/ui-theme/wallpaper"))
    {
        return next.run(request).await;
    }
    let headers = request.headers();
    let bearer = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let legacy = headers.get("x-auth-token").and_then(|v| v.to_str().ok());
    let query = request.uri().query().and_then(|q| {
        q.split('&')
            .find_map(|part| part.strip_prefix("access_token="))
    });
    let presented = [bearer, legacy, query].into_iter().flatten().next();
    let static_valid = static_token_valid(app.inner.token.as_deref(), presented);
    let session_valid = if static_valid {
        false
    } else if let Some(value) = presented {
        app.inner.sessions.lock().await.validate(value)
    } else {
        false
    };
    if static_valid || session_valid {
        next.run(request).await
    } else {
        let response = (StatusCode::UNAUTHORIZED, Json(json!({"ok":false,"error":{"code":"unauthorized","message":"authentication required"}}))).into_response();
        if path == "/modem-features" || path.starts_with("/modem-features/") || path.starts_with("/efs/") {
            efs_private(response)
        } else {
            response
        }
    }
}

fn static_token_valid(configured: Option<&str>, presented: Option<&str>) -> bool {
    configured.is_some_and(|wanted| {
        presented.is_some_and(|value| constant_time_eq(value.as_bytes(), wanted.as_bytes()))
    })
}

async fn auth_login(State(app): State<App>, headers: HeaderMap) -> Response {
    let Some((username, password)) = basic_credentials(&headers) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok":false,"error":"missing_credentials"})),
        )
            .into_response();
    };
    if !auth::verify_password(&username, &password).await {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok":false,"error":"invalid_credentials"})),
        )
            .into_response();
    }
    match app.inner.sessions.lock().await.issue() {
        Ok((token, expires_at)) => {
            (StatusCode::OK, Json(auth::token_reply(token, expires_at))).into_response()
        }
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"ok":false,"error":"token_issue_failed"})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
}

async fn auth_reset_password(State(app): State<App>) -> Response {
    let Some(ctl) = crate::u50_ctl::get() else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({
                "ok": false,
                "error": {
                    "code": "unsupported",
                    "message": "一键重置密码仅支持 U50 系列设备（U50 Pro / U50S）"
                }
            })),
        )
            .into_response();
    };
    match ctl.reset_password_to_admin().await {
        Ok(()) => match app.inner.sessions.lock().await.revoke_all_and_issue() {
            Ok((token, expires_at)) => (
                StatusCode::OK,
                Json(auth::token_reply(token, expires_at)),
            )
                .into_response(),
            Err(_) => (StatusCode::OK, Json(json!({"ok": true}))).into_response(),
        },
        Err(msg) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "ok": false,
                "error": {
                    "code": "reset_password_failed",
                    "message": msg
                }
            })),
        )
            .into_response(),
    }
}

async fn auth_change_password(
    State(app): State<App>,
    Json(req): Json<ChangePasswordRequest>,
) -> Response {
    let Some(ctl) = crate::u50_ctl::get() else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({
                "ok": false,
                "error": {
                    "code": "unsupported",
                    "message": "当前设备暂不支持在线修改管理密码"
                }
            })),
        )
            .into_response();
    };
    match ctl
        .change_password(&req.current_password, &req.new_password)
        .await
    {
        Ok(()) => match app.inner.sessions.lock().await.revoke_all_and_issue() {
            Ok((token, expires_at)) => (
                StatusCode::OK,
                Json(auth::token_reply(token, expires_at)),
            )
                .into_response(),
            Err(_) => (StatusCode::OK, Json(json!({"ok": true}))).into_response(),
        },
        Err(crate::u50_ctl::ChangePasswordError::InvalidCurrent) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": {
                    "code": "invalid_current_password",
                    "message": "当前密码不正确"
                }
            })),
        )
            .into_response(),
        Err(crate::u50_ctl::ChangePasswordError::SameAsCurrent) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": {
                    "code": "same_password",
                    "message": "新密码不能与当前密码相同"
                }
            })),
        )
            .into_response(),
        Err(crate::u50_ctl::ChangePasswordError::InvalidNew(msg)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": {
                    "code": "invalid_new_password",
                    "message": msg
                }
            })),
        )
            .into_response(),
        Err(crate::u50_ctl::ChangePasswordError::OemPaused) => (
            StatusCode::CONFLICT,
            Json(json!({
                "ok": false,
                "error": {
                    "code": "oem_access_paused",
                    "message": "当前处于官方后台避让模式，请先关闭避让后再修改密码"
                }
            })),
        )
            .into_response(),
        Err(crate::u50_ctl::ChangePasswordError::Failed(msg)) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "ok": false,
                "error": {
                    "code": "change_password_failed",
                    "message": format!("修改密码失败：{msg}")
                }
            })),
        )
            .into_response(),
    }
}

async fn auth_exchange(
    State(app): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let token = headers
        .get("x-web-token")
        .or_else(|| headers.get("x-zte-webtoken"))
        .and_then(|value| value.to_str().ok());
    let Some(token) = token.filter(|value| !value.is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok":false,"error":"missing_webtoken"})),
        )
            .into_response();
    };
    let mode = headers
        .get("x-z-mode")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or_default();
    let tag = headers
        .get("x-z-tag")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("zwrt-datad");
    if !auth::verify_webtoken(token, mode, &peer.ip().to_string(), tag).await {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok":false,"error":"invalid_webtoken"})),
        )
            .into_response();
    }
    match app.inner.sessions.lock().await.issue() {
        Ok((token, expires_at)) => {
            (StatusCode::OK, Json(auth::token_reply(token, expires_at))).into_response()
        }
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"ok":false,"error":"token_issue_failed"})),
        )
            .into_response(),
    }
}

fn basic_credentials(headers: &HeaderMap) -> Option<(String, String)> {
    let encoded = headers
        .get("authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Basic ")?;
    if encoded.len() > 1024 {
        return None;
    }
    let decoded = decode_base64(encoded)?;
    if decoded.len() > 512 || decoded.contains(&0) {
        return None;
    }
    let separator = decoded.iter().position(|b| *b == b':')?;
    if separator == 0 {
        return None;
    }
    let username = String::from_utf8(decoded[..separator].to_vec()).ok()?;
    let password = String::from_utf8(decoded[separator + 1..].to_vec()).ok()?;
    if username.len() >= 257 || password.len() >= 257 {
        return None;
    }
    Some((username, password))
}

fn decode_base64(value: &str) -> Option<Vec<u8>> {
    let mut acc = 0u32;
    let mut bits = 0u8;
    let mut out = Vec::new();
    for byte in value.bytes().filter(|b| !b.is_ascii_whitespace()) {
        if byte == b'=' {
            break;
        }
        let digit = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(digit);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
            acc &= if bits == 0 { 0 } else { (1 << bits) - 1 };
        }
    }
    Some(out)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

async fn index() -> &'static str {
    "zwrt-datad Rust rewrite\n"
}
async fn health() -> &'static str {
    "ok\n"
}
async fn version() -> Json<DatadVersion> {
    Json(Default::default())
}
async fn snapshot(State(app): State<App>) -> Json<Snapshot> {
    if let Some(ctl) = crate::u50_ctl::get()
        && ctl.touch_view()
    {
        app.ensure_u50_fresh().await;
    }
    let mut snapshot = app.snapshot().await;
    if let Some(Value::Object(bat)) = snapshot.fields.get_mut("battery") {
        let online = bat
            .get("charger_connect")
            .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n != 0)))
            .unwrap_or(false);
        let bypass = online && app.inner.charge_control.lock().await.is_bypass_holding();
        bat.insert("bypass_active".into(), json!(bypass));
    }
    if let Some(ctl) = crate::u50_ctl::get() {
        snapshot
            .fields
            .insert("oem_access".into(), ctl.oem_access_status().await);
    }
    // The U50 neighbor monitor toggles instantly in memory; the cached
    // snapshot would lag up to one sampler tick and make a client's
    // post-toggle readback race. Serve its status live.
    if let Some(ctl) = crate::u50_ctl::get()
        && let Ok(live) = ctl.neighbor_status().await
    {
        snapshot.fields.insert("neighbor".into(), live);
    }
    Json(snapshot)
}
async fn usb_status(State(app): State<App>) -> Json<Value> {
    app.ensure_u50_fresh().await;
    Json(
        app.snapshot()
            .await
            .fields
            .get("usb")
            .cloned()
            .unwrap_or(Value::Null),
    )
}
fn capability_controls() -> Vec<&'static str> {
    if let Some(ctl) = crate::u50_ctl::get() {
        let mut controls: Vec<&'static str> = crate::u50_ctl::CONTROLS
            .iter()
            .copied()
            .filter(|a| ctl.is_u50pro() || !a.starts_with("devui."))
            .collect();
        controls.extend_from_slice(&[
            "hosts.status",
            "hosts.save",
            "hosts.restore",
            "adblock.status",
            "adblock.set_enabled",
            "wifi_repeater.status",
            "wifi_repeater.scan",
            "wifi_repeater.set",
            "wifi_repeater.disconnect",
            "cat.status",
            "cat.set",
            "cat.mode",
            "cat.proxies",
            "cat.select",
            "nv.read",
            "nv.write_imei",
        ]);
        if crate::charge_control::is_available() {
            controls.extend_from_slice(&[
                "battery.charge_control.get",
                "battery.charge_control.set",
                "battery.charge_control.full_once",
            ]);
        }
        if crate::u50_powerbank::is_available() {
            controls.extend_from_slice(&["powerbank.status", "powerbank.set"]);
        }
        return controls;
    }
    let mut controls = vec![
        "hosts.status",
        "adblock.status",
        "adblock.set_enabled",
        "wifi_repeater.status",
        "wifi_repeater.scan",
        "wifi_repeater.set",
        "wifi_repeater.disconnect",
        "cat.status",
        "cat.set",
        "cat.mode",
        "cat.proxies",
        "cat.select",
        "device.login_info",
        "device.login",
        "device.logout",
        "device.session_status",
        "device.change_password",
        "wifi.status",
        "wifi.dual_band_status",
        "wifi.txpower.status",
        "wifi.advanced.status",
        "sleep.status",
        "usb.status",
        "power.direct_supply.status",
        "apn.list",
        "client.access",
        "neighbor.status",
        "neighbor.set",
        "state.refresh",
        "state.set_interval",
        "qos.reload",
    ];
    controls.extend_from_slice(crate::control::ACTIONS);
    if crate::charge_control::is_available() {
        controls.extend_from_slice(&[
            "battery.charge_control.get",
            "battery.charge_control.set",
            "battery.charge_control.full_once",
        ]);
    }
    controls
}

async fn capabilities() -> Json<Value> {
    let controls = capability_controls();
    let charge_control = crate::charge_control::is_available();
    Json(json!({
        "schema_version":1,
        "protocol":1,
        "events":["state"],
        "discovery":["ubus.list","ubus.list_verbose"],
        "passthrough":["ubus.call"],
        "transport":["http","sse"],
        "control":controls,
        "controls":controls,
        "battery_history":true,
        "charge_control":charge_control,
        "u50_password_reset":crate::u50_ctl::get().is_some(),
        "rewrite":"rust"
    }))
}

async fn events(State(app): State<App>) -> Response {
    let Ok(permit) = app.inner.sse_slots.clone().try_acquire_owned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"ok":false,"error":{"code":"sse_client_limit","message":"too many SSE clients"}})),
        )
            .into_response();
    };
    let viewer = crate::u50_ctl::get().map(|ctl| ctl.watch_view());
    app.ensure_u50_fresh().await;
    let stream = WatchStream::new(app.inner.tx.subscribe()).map(move |v| {
        let _keep_permit_alive = &permit;
        let _keep_viewer_alive = &viewer;
        Ok::<_, Infallible>(Event::default().event("state").json_data(v).unwrap())
    });
    Sse::new(stream)
        .keep_alive(axum::response::sse::KeepAlive::new())
        .into_response()
}

/// DIAG never leaves loopback until the caller's login token is validated.
/// This explicit check also covers the normally trusted local HTTP listener.
async fn signal_stream(State(app): State<App>, headers: HeaderMap) -> Response {
    let Some(token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !signal_token_valid(&app, &token).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(permit) = app.inner.signal_slots.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    // Startup/materialization are synchronous and must not block Tokio workers.
    match tokio::task::spawn_blocking(crate::u50_signal::stream_start).await {
        Ok(Ok(_)) => {}
        Ok(Err(reason)) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                format!("signal streamer unavailable: {reason}"),
            )
                .into_response();
        }
        _ => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "signal streamer unavailable",
            )
                .into_response();
        }
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let socket = loop {
        match tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, crate::u50_signal::STREAM_PORT))
            .await
        {
            Ok(s) => break s,
            Err(_) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(100)).await
            }
            Err(_) => {
                return (StatusCode::SERVICE_UNAVAILABLE, "signal streamer not ready")
                    .into_response();
            }
        }
    };
    let stream = signal_body(socket, permit, move || {
        let app = app.clone();
        let token = token.clone();
        async move { signal_token_valid(&app, &token).await }
    });
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, "no-store"),
            (
                header::HeaderName::from_static("x-signal-framing"),
                "diag-le32-v1",
            ),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

async fn signal_token_valid(app: &App, token: &str) -> bool {
    static_token_valid(app.inner.token.as_deref(), Some(token))
        || app.inner.sessions.lock().await.validate(token)
}

// Explicit auth on both listeners: the loopback listener otherwise permits
// selected local APIs, while EFS may expose or modify modem configuration.
fn efs_router(app: App) -> Router<App> {
    Router::new()
        .route("/modem-features", get(modem_features_catalog))
        .route("/modem-features/state", get(modem_features_state))
        .route("/modem-features/apply", post(modem_features_apply).layer(RequestBodyLimitLayer::new(2048)))
        .route("/modem-features/restore", post(modem_features_restore).layer(RequestBodyLimitLayer::new(2048)))
        .route("/efs/status", get(efs_status))
        .route("/efs/nvread", get(efs_nvread))
        .route("/efs/list", get(efs_list))
        .route("/efs/stat", get(efs_stat))
        .route("/efs/read", get(efs_read))
        .route("/efs/download", get(efs_download))
        .route(
            "/efs/write",
            post(efs_write).layer(RequestBodyLimitLayer::new(72 * 1024)),
        )
        .route(
            "/efs/upload",
            post(efs_upload).layer(RequestBodyLimitLayer::new(crate::efs::MAX_TRANSFER)),
        )
        .route(
            "/efs/delete",
            post(efs_delete).layer(RequestBodyLimitLayer::new(4096)),
        )
        .route(
            "/efs/mkdir",
            post(efs_mkdir).layer(RequestBodyLimitLayer::new(4096)),
        )
        .route(
            "/efs/rename",
            post(efs_rename).layer(RequestBodyLimitLayer::new(4096)),
        )
        .route_layer(middleware::from_fn_with_state(app, efs_auth))
}
async fn efs_auth(State(app): State<App>, request: Request, next: Next) -> Response {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if let Some(token) = token
        && signal_token_valid(&app, token).await
    {
        let mut response = next.run(request).await;
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    }
    efs_private((StatusCode::UNAUTHORIZED, Json(json!({"ok":false,"error":{"code":"unauthorized","message":"Bearer authentication required"}}))).into_response())
}
fn efs_private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
fn efs_invalid(message: &str) -> Response {
    efs_private(
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok":false,"error":{"code":"invalid_parameter","message":message}})),
        )
            .into_response(),
    )
}
fn efs_query<T>(
    query: Result<Query<T>, axum::extract::rejection::QueryRejection>,
) -> Result<T, &'static str> {
    query
        .map(|Query(v)| v)
        .map_err(|_| "invalid EFS query parameters")
}
fn efs_json<T>(payload: Result<Json<T>, JsonRejection>) -> Result<T, &'static str> {
    payload
        .map(|Json(v)| v)
        .map_err(|_| "invalid EFS JSON body")
}
async fn efs_execute(app: &App, operation: crate::efs::Operation) -> Response {
    let name = operation.name();
    match app.inner.efs.execute(operation).await {
        Ok(crate::efs::Output::Json(value)) => {
            app.record("efs", name, "success", "", "").await;
            efs_private(Json(value).into_response())
        }
        Ok(crate::efs::Output::Binary(bytes)) => {
            app.record("efs", name, "success", "", "").await;
            efs_private(
                (
                    [
                        (header::CONTENT_TYPE, "application/octet-stream"),
                        (
                            header::CONTENT_DISPOSITION,
                            "attachment; filename=\"efs-download.bin\"",
                        ),
                        (
                            header::HeaderName::from_static("x-content-type-options"),
                            "nosniff",
                        ),
                    ],
                    bytes,
                )
                    .into_response(),
            )
        }
        Err(error) => {
            let code = error.body["error"]["code"].as_str().unwrap_or("efs_failed");
            app.record("efs", name, "failed", code, "").await;
            efs_private((error.status, Json(error.body)).into_response())
        }
    }
}
async fn efs_status(State(app): State<App>) -> Response {
    efs_private(Json(app.inner.efs.status()).into_response())
}
fn modem_features_available() -> bool {
    crate::u50_ctl::get().is_some_and(|ctl| ctl.is_u50pro())
}
fn modem_features_unsupported() -> Response {
    efs_private(Json(json!({"ok":true,"available":false,"reason":"unsupported_model"})).into_response())
}
async fn modem_features_catalog(State(app): State<App>) -> Response {
    if !modem_features_available() { return modem_features_unsupported(); }
    efs_private(Json(json!({"ok":true,"available":true,"worker":app.inner.efs.status(),"items":crate::modem_features::catalog(),"runtime_effect_verified":false})).into_response())
}
async fn modem_features_state(State(app): State<App>) -> Response {
    if !modem_features_available() { return modem_features_unsupported(); }
    modem_features_response(crate::modem_features::state(&app.inner.efs, app.inner._data_dir.clone()).await)
}
fn modem_features_response(result: Result<Value, crate::efs::Error>) -> Response {
    match result {
        Ok(v) => efs_private(Json(v).into_response()),
        Err(e) => efs_private((e.status, Json(e.body)).into_response()),
    }
}
async fn modem_features_change(app: App, payload: Result<Json<crate::modem_features::Request>, JsonRejection>, restore: bool) -> Response {
    if !modem_features_available() { return modem_features_unsupported(); }
    let request = match efs_json(payload) { Ok(v) => v, Err(r) => return efs_invalid(r) };
    let ids = match request.validate(restore) { Ok(ids) => ids, Err(e) => return modem_features_response(Err(e)) };
    let result = crate::modem_features::change(&app.inner.efs, app.inner._data_dir.clone(), ids, restore).await;
    let action = if restore { "restore" } else { "apply" };
    app.record("modem-features", action, if result.is_ok() {"success"} else {"failed"}, "", "").await;
    modem_features_response(result)
}
async fn modem_features_apply(State(app): State<App>, payload: Result<Json<crate::modem_features::Request>, JsonRejection>) -> Response {
    modem_features_change(app, payload, false).await
}
async fn modem_features_restore(State(app): State<App>, payload: Result<Json<crate::modem_features::Request>, JsonRejection>) -> Response {
    modem_features_change(app, payload, true).await
}
fn decode_imei_from_nv550(data: &Value) -> Option<String> {
    if data.get("encoding").and_then(Value::as_str) != Some("hex") {
        return None;
    }
    if data.get("bytes").and_then(Value::as_u64) != Some(133) {
        return None;
    }
    let hex = data.get("hex").and_then(Value::as_str)?;
    if hex.len() != 266 {
        return None;
    }
    let mut b = [0u8; 133];
    for i in 0..133 {
        b[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    if b[0] != 0x26
        || b[1] != 0x26
        || b[2] != 2
        || b[131] != 0
        || b[132] != 0
        || b[3] != 8
        || (b[4] & 15) != 10
        || (b[4] >> 4) > 9
    {
        return None;
    }
    let mut out = String::with_capacity(15);
    out.push((b'0' + (b[4] >> 4)) as char);
    for &byte in &b[5..12] {
        let lo = byte & 15;
        let hi = byte >> 4;
        if lo > 9 || hi > 9 {
            return None;
        }
        out.push((b'0' + lo) as char);
        out.push((b'0' + hi) as char);
    }
    Some(out)
}

fn build_nvconfig_imei(imei: &str) -> Result<String, &'static str> {
    if imei.len() != 15
        || !imei.bytes().all(|c| c.is_ascii_digit())
        || imei.bytes().all(|c| c == b'0')
    {
        return Err("IMEI 必须为 15 位数字，且不能全为 0");
    }
    let d: Vec<u8> = imei.bytes().map(|c| c - b'0').collect();
    let mut b = [0u8; 9];
    b[0] = 8;
    b[1] = (d[0] << 4) | 10;
    for i in 0..7 {
        b[i + 2] = (d[i * 2 + 2] << 4) | d[i * 2 + 1];
    }
    let par = b
        .iter()
        .map(|x| format!("0x{x:02X}"))
        .collect::<Vec<_>>()
        .join(",");
    Ok(format!(
        "[NV_SYS0]\nset=1\ntype=2\nnvcode=550\nlen=9\npar={par}\n"
    ))
}

async fn efs_nvread(
    State(app): State<App>,
    query: Result<Query<crate::efs::NvReadQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    match efs_query(query) {
        Ok(q) => efs_execute(&app, crate::efs::Operation::NvRead(q)).await,
        Err(r) => efs_invalid(r),
    }
}
async fn efs_list(
    State(app): State<App>,
    query: Result<Query<crate::efs::PathQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    match efs_query(query) {
        Ok(q) => efs_execute(&app, crate::efs::Operation::List(q.path)).await,
        Err(r) => efs_invalid(r),
    }
}
async fn efs_stat(
    State(app): State<App>,
    query: Result<Query<crate::efs::PathQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    match efs_query(query) {
        Ok(q) => efs_execute(&app, crate::efs::Operation::Stat(q.path)).await,
        Err(r) => efs_invalid(r),
    }
}
async fn efs_read(
    State(app): State<App>,
    query: Result<Query<crate::efs::ReadQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    match efs_query(query) {
        Ok(q) => efs_execute(&app, crate::efs::Operation::Read(q)).await,
        Err(r) => efs_invalid(r),
    }
}
async fn efs_download(
    State(app): State<App>,
    query: Result<Query<crate::efs::PathQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    match efs_query(query) {
        Ok(q) => efs_execute(&app, crate::efs::Operation::Download(q.path)).await,
        Err(r) => efs_invalid(r),
    }
}
async fn efs_write(
    State(app): State<App>,
    payload: Result<Json<crate::efs::WriteRequest>, JsonRejection>,
) -> Response {
    match efs_json(payload) {
        Ok(v) => efs_execute(&app, crate::efs::Operation::Write(v)).await,
        Err(r) => efs_invalid(r),
    }
}
async fn efs_delete(
    State(app): State<App>,
    payload: Result<Json<crate::efs::DeleteRequest>, JsonRejection>,
) -> Response {
    match efs_json(payload) {
        Ok(v) => efs_execute(&app, crate::efs::Operation::Delete(v)).await,
        Err(r) => efs_invalid(r),
    }
}
async fn efs_mkdir(
    State(app): State<App>,
    payload: Result<Json<crate::efs::DirectoryRequest>, JsonRejection>,
) -> Response {
    match efs_json(payload) {
        Ok(v) => efs_execute(&app, crate::efs::Operation::Mkdir(v)).await,
        Err(r) => efs_invalid(r),
    }
}
async fn efs_rename(
    State(app): State<App>,
    payload: Result<Json<crate::efs::RenameRequest>, JsonRejection>,
) -> Response {
    match efs_json(payload) {
        Ok(v) => efs_execute(&app, crate::efs::Operation::Rename(v)).await,
        Err(r) => efs_invalid(r),
    }
}
async fn efs_upload(
    State(app): State<App>,
    query: Result<Query<crate::efs::PathQuery>, axum::extract::rejection::QueryRejection>,
    bytes: axum::body::Bytes,
) -> Response {
    match efs_query(query) {
        Ok(q) => {
            efs_execute(
                &app,
                crate::efs::Operation::Upload {
                    path: q.path,
                    bytes: bytes.to_vec(),
                },
            )
            .await
        }
        Err(r) => efs_invalid(r),
    }
}

fn signal_body<F, V>(
    socket: tokio::net::TcpStream,
    permit: tokio::sync::OwnedSemaphorePermit,
    validate: F,
) -> impl futures_util::Stream<Item = Result<Vec<u8>, std::io::Error>> + Send
where
    F: FnMut() -> V + Send,
    V: std::future::Future<Output = bool> + Send,
{
    use tokio::io::AsyncReadExt;
    futures_util::stream::unfold(
        (socket, permit, validate, tokio::time::Instant::now()),
        |(mut socket, permit, mut validate, mut checked)| async move {
            let mut buffer = vec![0u8; 32 * 1024];
            loop {
                if checked.elapsed() >= Duration::from_secs(10) {
                    if !validate().await {
                        return None;
                    }
                    checked = tokio::time::Instant::now();
                }
                match tokio::time::timeout(Duration::from_secs(1), socket.read(&mut buffer)).await {
                    Ok(Ok(0)) | Ok(Err(_)) => return None,
                    Ok(Ok(n)) => {
                        buffer.truncate(n);
                        return Some((Ok(buffer), (socket, permit, validate, checked)));
                    }
                    Err(_) => continue,
                }
            }
        },
    )
}
#[derive(Deserialize)]
struct ListQuery {
    verbose: Option<u8>,
}
async fn ubus_list(Query(q): Query<ListQuery>) -> Response {
    result(state::ubus_list(q.verbose == Some(1)).await)
}
async fn ubus_call(Json(req): Json<UbusCall>) -> Response {
    let service = req.service.clone();
    let method = req.method.clone();
    match state::ubus(&req.service, &req.method, req.args).await {
        Ok(value) => (
            StatusCode::OK,
            Json(json!({"ok":true,"service":service,"method":method,"result":value})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"ok":false,"error":{"code":"device_call_failed","message":e}})),
        )
            .into_response(),
    }
}
async fn control(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    payload: Result<Json<Value>, JsonRejection>,
) -> Response {
    let _ = method;
    let Json(body) = match payload {
        Ok(body) => body,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"ok":false,"error":{"code":"invalid_request","message":"request body must be valid JSON"}})),
            )
                .into_response();
        }
    };
    let action = body
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if action.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok":false,"error":{"code":"invalid_request","message":"missing action"}})),
        )
            .into_response();
    }
    if body.get("params").is_some_and(|params| !params.is_object()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok":false,"action":action,"error":{"code":"invalid_request","message":"params must be a JSON object"}})),
        )
            .into_response();
    }
    if let Some(ctl) = crate::u50_ctl::get()
        && crate::u50_ctl::READ_ACTIONS.contains(&action)
    {
        return match ctl
            .read_model(action, body.get("params").unwrap_or(&json!({})))
            .await
        {
            crate::control::Outcome::Ok(value) => control_ok(action, value),
            crate::control::Outcome::Invalid(error) => invalid_parameter(action, &error),
            crate::control::Outcome::Failed(error) => control_failed(action, error),
            crate::control::Outcome::NotHandled => {
                control_failed(action, "read action unavailable".into())
            }
        };
    }
    if action == "neighbor.set"
        && let Some(ctl) = crate::u50_ctl::get()
    {
        // The U50 runtime serves neighbor monitoring from its own OEM reads;
        // the generic diag-collector manager is the mainline path only.
        let outcome = match body
            .get("params")
            .and_then(|v| v.get("enabled"))
            .and_then(Value::as_bool)
        {
            Some(enabled) => ctl.neighbor_set(enabled).await,
            None => crate::control::Outcome::Invalid("enabled must be boolean".into()),
        };
        return match outcome {
            crate::control::Outcome::Ok(value) => control_ok(action, value),
            crate::control::Outcome::Invalid(error) => invalid_parameter(action, &error),
            crate::control::Outcome::Failed(error) => control_failed(action, error),
            crate::control::Outcome::NotHandled => {
                control_failed(action, "neighbor action unavailable".into())
            }
        };
    }
    if action.starts_with("hosts.") {
        if !webshell_auth(&app, &headers, false).await {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        if action == "hosts.status" {
            if body
                .get("params")
                .is_some_and(|v| !v.as_object().is_some_and(Map::is_empty))
            {
                return invalid_parameter(action, "hosts.status accepts no parameters");
            }
            return control_ok(action, app.panel_hosts_status().await);
        }
        if matches!(action, "hosts.save" | "hosts.restore") {
            if body.get("confirmed").and_then(Value::as_bool) != Some(true) {
                return invalid_parameter(action, "hosts writes require confirmed=true");
            }
            return match app
                .panel_hosts_action(action, body.get("params").cloned().unwrap_or(json!({})))
                .await
            {
                Ok(revision) => control_ok(action, json!({"revision":revision})),
                Err(code) => (
                    StatusCode::CONFLICT,
                    Json(json!({"ok":false,"action":action,"error":{"code":code}})),
                )
                    .into_response(),
            };
        }
    }
    if action == "adblock.status" {
        let view = app.inner.adblock.lock().await.summary_view();
        return control_ok(action, view);
    }
    if action == "adblock.set_enabled" {
        let enabled = match body.get("params").and_then(|v| v.get("enabled")) {
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) if n.as_i64() == Some(1) => true,
            Some(Value::Number(n)) if n.as_i64() == Some(0) => false,
            _ => return invalid_parameter(action, "enabled must be boolean"),
        };
        let res = app.inner.adblock.lock().await.set_enabled(enabled);
        return match res {
            Ok(view) => control_ok(action, view),
            Err(err) => (
                StatusCode::BAD_GATEWAY,
                Json(json!({"ok":false,"action":action,"error":{"code":"adblock_apply_failed","message":err}})),
            )
                .into_response(),
        };
    }
    if action == "powerbank.status" {
        let view = app.inner.powerbank.lock().await.status_view();
        return control_ok(action, view);
    }
    if action == "powerbank.set" {
        let params = body.get("params").cloned().unwrap_or_else(|| json!({}));
        let input: crate::u50_powerbank::UpdateInput = match serde_json::from_value(params) {
            Ok(v) => v,
            Err(e) => return invalid_parameter(action, &format!("invalid params: {e}")),
        };
        let res = app.inner.powerbank.lock().await.update(input);
        return match res {
            Ok(view) => control_ok(action, view),
            Err(err) => (
                StatusCode::BAD_REQUEST,
                Json(json!({"ok":false,"action":action,"error":{"code":"powerbank_failed","message":err}})),
            )
                .into_response(),
        };
    }
    if action == "wifi_repeater.status" {
        let rep = app.inner.wifi_repeater.clone();
        let view = tokio::task::spawn_blocking(move || {
            rep.lock().map(|g| g.status_view()).unwrap_or_else(|_| json!({}))
        })
        .await
        .unwrap_or_else(|_| json!({}));
        return control_ok(action, view);
    }
    if action == "wifi_repeater.scan" {
        let rep = app.inner.wifi_repeater.clone();
        let res = tokio::task::spawn_blocking(move || {
            rep.lock()
                .map_err(|_| "repeater lock poisoned".to_owned())
                .and_then(|mut g| g.scan())
        })
        .await
        .unwrap_or_else(|e| Err(format!("scan task failed: {e}")));
        return match res {
            Ok(view) => control_ok(action, view),
            Err(err) => (
                StatusCode::BAD_GATEWAY,
                Json(json!({"ok":false,"action":action,"error":{"code":"repeater_scan_failed","message":err}})),
            )
                .into_response(),
        };
    }
    if action == "wifi_repeater.set" {
        let params = body.get("params").cloned().unwrap_or_else(|| json!({}));
        let input: crate::wifi_repeater::UpdateInput = match serde_json::from_value(params) {
            Ok(v) => v,
            Err(e) => return invalid_parameter(action, &format!("invalid params: {e}")),
        };
        let rep = app.inner.wifi_repeater.clone();
        let res = tokio::task::spawn_blocking(move || {
            rep.lock()
                .map_err(|_| "repeater lock poisoned".to_owned())
                .and_then(|mut g| g.update(input))
        })
        .await
        .unwrap_or_else(|e| Err(format!("repeater task failed: {e}")));
        return match res {
            Ok(view) => control_ok(action, view),
            Err(err) => (
                StatusCode::BAD_REQUEST,
                Json(json!({"ok":false,"action":action,"error":{"code":"repeater_failed","message":err}})),
            )
                .into_response(),
        };
    }
    if action == "wifi_repeater.disconnect" {
        let rep = app.inner.wifi_repeater.clone();
        let res = tokio::task::spawn_blocking(move || {
            rep.lock()
                .map_err(|_| "repeater lock poisoned".to_owned())
                .and_then(|mut g| g.disconnect())
        })
        .await
        .unwrap_or_else(|e| Err(format!("repeater task failed: {e}")));
        return match res {
            Ok(view) => control_ok(action, view),
            Err(err) => (
                StatusCode::BAD_GATEWAY,
                Json(json!({"ok":false,"action":action,"error":{"code":"repeater_failed","message":err}})),
            )
                .into_response(),
        };
    }
    if action == "cat.status" {
        let cat = app.inner.cat_keeper.clone();
        let view = tokio::task::spawn_blocking(move || {
            cat.lock().map(|mut g| g.status_json()).unwrap_or_else(|_| json!({}))
        })
        .await
        .unwrap_or_else(|_| json!({}));
        return control_ok(action, view);
    }
    if action == "cat.set" {
        let params = body.get("params").cloned().unwrap_or_else(|| json!({}));
        let input: crate::cat_keeper::UpdateInput = match serde_json::from_value(params) {
            Ok(v) => v,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"ok":false,"action":action,"error":{"code":"invalid_params","message":e.to_string()}})),
                )
                    .into_response();
            }
        };
        let cat = app.inner.cat_keeper.clone();
        let res = tokio::task::spawn_blocking(move || {
            let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
            let was_running = g.running_pid().is_some();
            let view = g.update_config(input)?;
            let restore = if g.running_pid().is_some() && !was_running {
                let (u, s) = g.controller_endpoint();
                Some((u, s, g.selected_groups()))
            } else {
                None
            };
            Ok::<(Value, Option<(String, String, std::collections::BTreeMap<String, String>)>), String>((view, restore))
        })
        .await
        .unwrap_or_else(|e| Err(format!("cat task failed: {e}")));
        return match res {
            Ok((view, restore)) => {
                if let Some((u, s, groups)) = restore {
                    tokio::spawn(async move {
                        crate::cat_keeper::restore_selected_groups(&u, &s, &groups).await;
                    });
                }
                control_ok(action, view)
            }
            Err(err) => (
                StatusCode::BAD_REQUEST,
                Json(json!({"ok":false,"action":action,"error":{"code":"cat_failed","message":err}})),
            )
                .into_response(),
        };
    }
    if action == "cat.mode" {
        let mode = body
            .get("params")
            .and_then(|p| p.get("mode"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let endpoint = {
            let Ok(mut g) = app.inner.cat_keeper.lock() else {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"ok":false,"action":action,"error":{"code":"cat_failed","message":"cat lock poisoned"}})),
                )
                    .into_response();
            };
            if let Err(err) = g.set_rule_mode(&mode) {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"ok":false,"action":action,"error":{"code":"cat_failed","message":err}})),
                )
                    .into_response();
            }
            if g.running_pid().is_some() {
                Some(g.controller_endpoint())
            } else {
                None
            }
        };
        if let Some((base, secret)) = endpoint {
            if let Ok(client) = reqwest::Client::builder()
                .timeout(Duration::from_secs(4))
                .build()
            {
                let req_body = serde_json::to_vec(&json!({ "mode": mode })).unwrap_or_default();
                let _ = client
                    .patch(format!("{base}/configs"))
                    .bearer_auth(&secret)
                    .header("Content-Type", "application/json")
                    .body(req_body)
                    .send()
                    .await;
            }
        }
        let cat = app.inner.cat_keeper.clone();
        let view = tokio::task::spawn_blocking(move || {
            cat.lock()
                .map(|mut g| g.status_json())
                .unwrap_or_else(|_| json!({}))
        })
        .await
        .unwrap_or_else(|_| json!({}));
        return control_ok(action, view);
    }
    if action == "cat.proxies" {
        let (endpoint, rule_mode) = {
            let Ok(mut g) = app.inner.cat_keeper.lock() else {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"ok":false,"action":action,"error":{"code":"cat_failed","message":"cat lock poisoned"}})),
                )
                    .into_response();
            };
            if g.running_pid().is_none() {
                return control_ok(action, json!({ "running": false, "groups": [] }));
            }
            (g.controller_endpoint(), g.rule_mode())
        };
        let client = match reqwest::Client::builder()
            .timeout(Duration::from_secs(4))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({"ok":false,"action":action,"error":{"code":"cat_controller_failed","message":e.to_string()}})),
                )
                    .into_response();
            }
        };
        let resp = client
            .get(format!("{}/proxies", endpoint.0))
            .bearer_auth(&endpoint.1)
            .send()
            .await;
        let raw_json: Value = match resp {
            Ok(r) if r.status().is_success() => match r.bytes().await {
                Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|_| json!({})),
                Err(_) => json!({}),
            },
            _ => {
                return control_ok(action, json!({ "running": true, "groups": [] }));
            }
        };
        let proxies_map = raw_json
            .get("proxies")
            .and_then(Value::as_object);
        let mut groups: Vec<(u8, String, Value)> = Vec::new();
        if let Some(map) = proxies_map {
            for (gname, info) in map {
                let gtype = info.get("type").and_then(Value::as_str).unwrap_or("");
                if !matches!(gtype, "Selector" | "URLTest" | "Fallback" | "LoadBalance") {
                    continue;
                }
                let Some(all) = info.get("all").and_then(Value::as_array) else {
                    continue;
                };
                if all.is_empty() {
                    continue;
                }
                let now = info.get("now").and_then(Value::as_str).unwrap_or("");
                let selectable = gtype == "Selector";
                let mut nodes: Vec<Value> = Vec::new();
                for n in all.iter().take(64) {
                    let Some(nname) = n.as_str() else { continue };
                    let delay = map
                        .get(nname)
                        .and_then(|ni| ni.get("history"))
                        .and_then(Value::as_array)
                        .and_then(|h| h.last())
                        .and_then(|entry| entry.get("delay"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    nodes.push(json!({ "name": nname, "delay": delay }));
                }
                let rank: u8 = if gname == "GLOBAL" {
                    if rule_mode == "global" { 0 } else { 3 }
                } else if selectable {
                    1
                } else {
                    2
                };
                groups.push((
                    rank,
                    gname.clone(),
                    json!({
                        "name": gname,
                        "type": gtype,
                        "now": now,
                        "selectable": selectable,
                        "nodes": nodes,
                    }),
                ));
            }
        }
        groups.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let compact: Vec<Value> = groups.into_iter().take(24).map(|(_, _, v)| v).collect();
        return control_ok(action, json!({ "running": true, "groups": compact }));
    }
    if action == "cat.select" {
        let params = body.get("params").and_then(Value::as_object);
        let group = params
            .and_then(|p| p.get("group"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let name = params
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        if group.is_empty() || name.is_empty() {
            return invalid_parameter(action, "group and name are required");
        }
        let endpoint = {
            let Ok(mut g) = app.inner.cat_keeper.lock() else {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"ok":false,"action":action,"error":{"code":"cat_failed","message":"cat lock poisoned"}})),
                )
                    .into_response();
            };
            if g.running_pid().is_none() {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"ok":false,"action":action,"error":{"code":"cat_not_running","message":"养猫核心尚未运行"}})),
                )
                    .into_response();
            }
            g.controller_endpoint()
        };
        let client = match reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({"ok":false,"action":action,"error":{"code":"cat_controller_failed","message":e.to_string()}})),
                )
                    .into_response();
            }
        };
        let enc_group = crate::cat_keeper::percent_encode_path_segment(&group);
        let req_body = serde_json::to_vec(&json!({ "name": name })).unwrap_or_default();
        let resp = client
            .put(format!("{}/proxies/{enc_group}", endpoint.0))
            .bearer_auth(&endpoint.1)
            .header("Content-Type", "application/json")
            .body(req_body)
            .send()
            .await;
        return match resp {
            Ok(r) if r.status().is_success() => {
                if let Ok(mut g) = app.inner.cat_keeper.lock() {
                    let _ = g.remember_group_selection(&group, &name);
                }
                control_ok(action, json!({ "group": group, "name": name }))
            }
            Ok(r) => {
                let err_text = r.text().await.unwrap_or_default();
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"ok":false,"action":action,"error":{"code":"cat_select_failed","message": if err_text.is_empty() { "切换节点失败".to_owned() } else { err_text }}})),
                )
                    .into_response()
            }
            Err(e) => (
                StatusCode::BAD_GATEWAY,
                Json(json!({"ok":false,"action":action,"error":{"code":"cat_controller_failed","message":e.to_string()}})),
            )
                .into_response(),
        };
    }
    if action == "nv.read" {
        let Some(item_u64) = body
            .get("params")
            .and_then(|p| p.get("item"))
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
            })
            .filter(|&v| v <= u16::MAX as u64)
        else {
            return invalid_parameter(action, "NV 编号必须为 0–65535");
        };
        let item = item_u64 as u16;
        return match app
            .inner
            .efs
            .execute(crate::efs::Operation::NvRead(crate::efs::NvReadQuery { item }))
            .await
        {
            Ok(crate::efs::Output::Json(value)) => {
                app.record("nv", "read", "success", "", "").await;
                let data = value.get("data").unwrap_or(&Value::Null);
                let hex = data
                    .get("hex")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let bytes = data.get("bytes").and_then(Value::as_u64).unwrap_or(0);
                let imei = if item == 550 {
                    decode_imei_from_nv550(data).unwrap_or_default()
                } else {
                    String::new()
                };
                control_ok(
                    action,
                    json!({
                        "item": item,
                        "bytes": bytes,
                        "hex": hex,
                        "imei": imei,
                    }),
                )
            }
            Ok(crate::efs::Output::Binary(_)) => {
                control_failed(action, "unexpected binary nvread".to_owned())
            }
            Err(err) => {
                let code = err.body["error"]["code"]
                    .as_str()
                    .unwrap_or("nv_failed")
                    .to_owned();
                let message = err.body["error"]["message"]
                    .as_str()
                    .unwrap_or("NV 读取失败")
                    .to_owned();
                app.record("nv", "read", "failed", &code, "").await;
                (
                    err.status,
                    Json(json!({
                        "ok": false,
                        "action": action,
                        "error": { "code": code, "message": message }
                    })),
                )
                    .into_response()
            }
        };
    }
    if action == "nv.write_imei" {
        let imei = body
            .get("params")
            .and_then(|p| p.get("imei"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let config = match build_nvconfig_imei(&imei) {
            Ok(cfg) => cfg,
            Err(msg) => return invalid_parameter(action, msg),
        };
        return match app
            .inner
            .efs
            .execute(crate::efs::Operation::Upload {
                path: "/nvefs/nvconfig.ini".into(),
                bytes: config.as_bytes().to_vec(),
            })
            .await
        {
            Ok(_) => {
                app.record("nv", "write_imei", "success", "", "").await;
                control_ok(
                    action,
                    json!({
                        "path": "/nvefs/nvconfig.ini",
                        "imei": imei,
                        "config": config,
                    }),
                )
            }
            Err(err) => {
                let code = err.body["error"]["code"]
                    .as_str()
                    .unwrap_or("nv_write_failed")
                    .to_owned();
                let message = err.body["error"]["message"]
                    .as_str()
                    .unwrap_or("写入 nvconfig.ini 失败")
                    .to_owned();
                app.record("nv", "write_imei", "failed", &code, "").await;
                (
                    err.status,
                    Json(json!({
                        "ok": false,
                        "action": action,
                        "error": { "code": code, "message": message }
                    })),
                )
                    .into_response()
            }
        };
    }
    if action == "battery.charge_control.get" {
        let live = tokio::task::spawn_blocking(crate::battery_history::read_live)
            .await
            .unwrap_or_default();
        let snap = app.inner.charge_control.lock().await.snapshot(&live);
        return control_ok(action, snap);
    }
    if action == "battery.charge_control.set" {
        let params = body.get("params").and_then(Value::as_object);
        let Some(mode) = params
            .and_then(|p| p.get("mode"))
            .and_then(Value::as_str)
            .and_then(ChargeMode::parse)
        else {
            return invalid_parameter(action, "mode must be off, limit, or bypass");
        };
        let parse_opt_i32 = |key: &str| -> Result<Option<i32>, String> {
            match params.and_then(|p| p.get(key)) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Number(n)) => n
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok())
                    .map(Some)
                    .ok_or_else(|| format!("{key} must be an integer")),
                _ => Err(format!("{key} must be an integer")),
            }
        };
        let stop_pct = match parse_opt_i32("stop_pct") {
            Ok(v) => v,
            Err(e) => return invalid_parameter(action, &e),
        };
        let start_pct = match parse_opt_i32("start_pct") {
            Ok(v) => v,
            Err(e) => return invalid_parameter(action, &e),
        };
        let live = tokio::task::spawn_blocking(crate::battery_history::read_live)
            .await
            .unwrap_or_default();
        let res = app
            .inner
            .charge_control
            .lock()
            .await
            .update(mode, stop_pct, start_pct, &live);
        return match res {
            Ok(snap) => control_ok(action, snap),
            Err(err) => invalid_parameter(action, &err),
        };
    }
    if action == "battery.charge_control.full_once" {
        let enabled = match body
            .get("params")
            .and_then(|v| v.get("enabled"))
        {
            None | Some(Value::Null) => true,
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) if n.as_i64() == Some(1) => true,
            Some(Value::Number(n)) if n.as_i64() == Some(0) => false,
            _ => return invalid_parameter(action, "enabled must be boolean"),
        };
        let live = tokio::task::spawn_blocking(crate::battery_history::read_live)
            .await
            .unwrap_or_default();
        let res = app
            .inner
            .charge_control
            .lock()
            .await
            .set_full_once(enabled, &live);
        return match res {
            Ok(snap) => control_ok(action, snap),
            Err(err) => invalid_parameter(action, &err),
        };
    }
    if action == "neighbor.status" {
        return (StatusCode::OK,Json(json!({"ok":true,"action":action,"result":app.inner.neighbor.lock().await.status()}))).into_response();
    }
    if action == "neighbor.set" {
        let enabled = body
            .get("params")
            .and_then(|v| v.get("enabled"))
            .and_then(Value::as_bool);
        let Some(enabled) = enabled else {
            return (StatusCode::BAD_REQUEST,Json(json!({"ok":false,"action":action,"error":{"code":"invalid_parameter","message":"enabled must be boolean"}}))).into_response();
        };
        return match app.inner.neighbor.lock().await.set_enabled(enabled).await {Ok(value)=>(StatusCode::OK,Json(json!({"ok":true,"action":action,"result":value}))).into_response(),Err(error)=>(StatusCode::BAD_GATEWAY,Json(json!({"ok":false,"action":action,"error":{"code":"device_call_failed","message":error}}))).into_response()};
    }
    if action == "schedule.reboot.set" {
        let params = body.get("params").and_then(Value::as_object);
        if params.is_none_or(|params| params.len() != 2) {
            return invalid_parameter(action, "enabled and time are the only accepted fields");
        }
        let enabled = params
            .and_then(|params| params.get("enabled"))
            .and_then(Value::as_bool);
        let time = params
            .and_then(|params| params.get("time"))
            .and_then(Value::as_str);
        let (Some(enabled), Some(time)) = (enabled, time) else {
            return invalid_parameter(action, "enabled must be boolean and time must be HH:MM");
        };
        let conflict = reboot_schedule::oem_conflict().await;
        let result = app.inner.schedule.lock().await.set(enabled, time, conflict);
        return match result {
            Ok(value) => {
                let refresh = app.clone();
                tokio::spawn(async move { refresh.refresh_snapshot().await });
                control_ok(action, value)
            }
            Err(error) => invalid_parameter(action, &error),
        };
    }
    if action == "schedule.task.put" {
        let params = body.get("params").cloned().unwrap_or(Value::Null);
        let input: TaskInput = match serde_json::from_value(params) {
            Ok(input) => input,
            Err(_) => return invalid_parameter(action, "invalid scheduled task"),
        };
        return match app.panel_task_upsert(input).await {
            Ok(value) => control_ok(action, value),
            Err(error) if error == "task_storage_failed" => control_failed(action, error),
            Err(error) => invalid_parameter(action, &error),
        };
    }
    if action == "schedule.task.remove" {
        let params = body.get("params").and_then(Value::as_object);
        let id = params
            .filter(|params| params.len() == 1)
            .and_then(|params| params.get("id"))
            .and_then(Value::as_str);
        let Some(id) = id else {
            return invalid_parameter(action, "id is required");
        };
        return match app.panel_task_remove(id).await {
            Ok(value) => control_ok(action, value),
            Err(error) if error == "task_storage_failed" => control_failed(action, error),
            Err(error) => invalid_parameter(action, &error),
        };
    }
    if action == "speedtest.start" {
        let params = body.get("params").unwrap_or(&Value::Null);
        return match SpeedTest::start(app.inner.speedtest.clone(), params).await {
            Ok(value) => {
                let refresh = app.clone();
                tokio::spawn(async move { refresh.refresh_snapshot().await });
                control_ok(action, value)
            }
            Err(error) => invalid_parameter(action, error),
        };
    }
    if action == "speedtest.stop" {
        if !body
            .get("params")
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty)
        {
            return invalid_parameter(action, "stop accepts no params");
        }
        let value = SpeedTest::stop(app.inner.speedtest.clone()).await;
        let refresh = app.clone();
        tokio::spawn(async move { refresh.refresh_snapshot().await });
        return control_ok(action, value);
    }
    if action == "cloud.remote_features.set" {
        let params = body.get("params").cloned().unwrap_or(Value::Null);
        let input: RemoteFeatures = match serde_json::from_value(params) {
            Ok(input) => input,
            Err(_) => return invalid_parameter(action, "invalid remote features"),
        };
        return match app.cloud_panel_save_features(input).await {
            Ok(value) => control_ok(action, value),
            Err(error) if error == "保存配置失败" => control_failed(action, error),
            Err(error) => invalid_parameter(action, &error),
        };
    }
    if action == "sms.forward.set" {
        let params = body.get("params").cloned().unwrap_or(Value::Null);
        let input: SmsForwardUpdate = match serde_json::from_value(params) {
            Ok(input) => input,
            Err(_) => return invalid_parameter(action, "invalid SMS forwarding config"),
        };
        return match app.panel_sms_forward_update(input).await {
            Ok(value) => control_ok(action, value),
            Err(error) if error == "forward_storage_failed" => control_failed(action, error),
            Err(error) => invalid_parameter(action, &error),
        };
    }
    if action == "sms.forward.test" {
        if !body
            .get("params")
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty)
        {
            return invalid_parameter(action, "test accepts no params");
        }
        return match app.panel_sms_forward_test().await {
            Ok(value) => control_ok(action, value),
            Err(error) => control_failed(action, error),
        };
    }
    if action == "device.login_info" {
        return readonly_ubus(action, "zwrt_web", "web_login_info", json!({})).await;
    }
    if action == "device.login" {
        let password_hash = body
            .get("params")
            .and_then(|value| value.get("password_hash"))
            .and_then(Value::as_str)
            .filter(|value| {
                value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
            });
        let Some(password_hash) = password_hash else {
            return invalid_parameter(
                action,
                "password_hash must be a 64 character SHA-256 hex value",
            );
        };
        let password_hash = password_hash.to_ascii_uppercase();
        return match state::ubus("zwrt_web", "web_login", json!({"password":password_hash})).await {
            Ok(value)
                if value.get("result").and_then(Value::as_i64) == Some(0)
                    && value
                        .get("ubus_rpc_session")
                        .and_then(Value::as_str)
                        .is_some_and(|token| !token.is_empty()) =>
            {
                let token = value["ubus_rpc_session"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                *app.inner.device_session.lock().await = Some(DeviceSession {
                    _token: token,
                    _password_hash: password_hash,
                });
                control_ok(action, value)
            }
            Ok(_) => control_failed(action, "device login rejected".into()),
            Err(error) => control_failed(action, error),
        };
    }
    if action == "device.logout" {
        *app.inner.device_session.lock().await = None;
        return control_ok(action, json!({"logged_in":false}));
    }
    if action == "device.session_status" {
        return control_ok(
            action,
            json!({"logged_in":app.inner.device_session.lock().await.is_some()}),
        );
    }
    if action == "device.change_password" {
        let valid_hash = |name: &str| {
            body.get("params")
                .and_then(|v| v.get(name))
                .and_then(Value::as_str)
                .filter(|v| v.len() == 64 && v.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .map(|v| v.to_ascii_uppercase())
        };
        let (Some(old_hash), Some(new_hash)) = (valid_hash("old_hash"), valid_hash("new_hash"))
        else {
            return invalid_parameter(action, "old_hash and new_hash must be SHA-256 hex values");
        };
        return match state::ubus(
            "zwrt_web",
            "web_change_password",
            json!({"password_old":old_hash,"password_new":new_hash}),
        )
        .await
        {
            Ok(value) => {
                *app.inner.device_session.lock().await = None;
                control_ok(action, value)
            }
            Err(error) => control_failed(action, error),
        };
    }
    if action == "wifi.dual_band_status" {
        return match crate::wifi::dual_band_status().await {
            Ok(value) => control_ok(action, value),
            Err(error) => control_failed(action, error),
        };
    }
    if action == "wifi.status" {
        let mut result = serde_json::Map::new();
        for section in ["main_2g", "main_5g"] {
            let mut item = serde_json::Map::new();
            for field in [
                "ssid",
                "key",
                "encryption",
                "disabled",
                "hidden",
                "isolate",
                "pmf",
                "maxassoc",
            ] {
                item.insert(
                    field.into(),
                    json!(state::uci_read(&format!("wireless.{section}.{field}")).await),
                );
            }
            result.insert(section.into(), Value::Object(item));
        }
        return control_ok(action, Value::Object(result));
    }
    if action == "wifi.txpower.status" {
        let model = state::uci_read("zwrt_common_info.common_config.model_name").await;
        let hardware = state::uci_read("zwrt_common_info.common_config.hardware_version").await;
        if model != "MU5252" && !hardware.starts_with("MU5252_") {
            return (StatusCode::BAD_REQUEST,Json(json!({"ok":false,"action":action,"error":{"code":"invalid_parameter","message":"wifi power control is only supported on MU5252"}}))).into_response();
        }
        let mut result = Map::new();
        for (band, section, factory_limit) in [("2g", "wifi0", 19), ("5g", "wifi1", 18)] {
            let mut values = Vec::new();
            for option in ["disabled", "txpowerpercent", "txpower", "max_power"] {
                let raw = state::uci_read(&format!("wireless.{section}.{option}")).await;
                let Ok(value) = raw.parse::<i64>() else {
                    return control_failed(
                        action,
                        format!("failed to read {band} wifi power configuration"),
                    );
                };
                values.push(value);
            }
            result.insert(band.into(), json!({"enabled":values[0]==0,"percent":values[1],"txpower_dbm":values[2],"limit_dbm":values[3],"factory_limit_dbm":factory_limit}));
        }
        return control_ok(action, Value::Object(result));
    }
    if action == "wifi.advanced.status" {
        return match crate::wifi::advanced_status().await {
            Ok(value) => control_ok(action, value),
            Err(error) => control_failed(action, error),
        };
    }
    if action == "wireless.config" {
        let mutating = body.get("params").is_some_and(|params| {
            params.get("country").is_some() || params.get("channel").is_some()
        });
        if !mutating {
            return match crate::wifi::wireless_config_status().await {
                Ok(value) => control_ok(action, value),
                Err(error) => control_failed(action, error),
            };
        }
    }
    if action == "sleep.status" {
        return control_ok(
            action,
            json!({
                "idle_seconds":state::uci_read("zwrt_sleep.ztmp_time.SysIdTime").await,
                "enabled":state::uci_read("zwrt_sleep.ztmp_switch.sleepSwitch").await,
                "wakeup":state::uci_read("zwrt_sleep.ztmp_switch.wakeupSwitch").await,
                "status":state::uci_read("zwrt_sleep.ztmp_status.sleepStatus").await,
            }),
        );
    }
    if action == "usb.status" {
        let typec = state::ubus("zwrt_bsp.typec", "list", json!({})).await;
        let usb = state::ubus("zwrt_bsp.usb", "list", json!({})).await;
        return match (typec, usb) {
            (Ok(typec), Ok(usb)) => control_ok(
                action,
                json!({"typec":typec,"usb":usb,"link":app.snapshot().await.fields.get("usb")}),
            ),
            (Err(error), _) | (_, Err(error)) => control_failed(action, error),
        };
    }
    if action == "power.direct_supply.status" {
        return match state::ubus("zwrt_bsp.charger", "list", json!({})).await {
            Ok(value) => {
                let result = match value
                    .get("direct_power_supply_mode")
                    .and_then(Value::as_str)
                {
                    Some("enable") => json!({"supported":true,"enabled":true,"mode":"enable"}),
                    Some("disable") => json!({"supported":true,"enabled":false,"mode":"disable"}),
                    Some(_) => json!({"supported":true,"enabled":Value::Null,"mode":Value::Null}),
                    None => json!({"supported":false,"enabled":Value::Null,"mode":Value::Null}),
                };
                control_ok(action, result)
            }
            Err(error) => control_failed(action, error),
        };
    }
    if action == "apn.list" {
        let values = tokio::join!(
            state::ubus("zwrt_apn_object", "get_apn_mode", json!({})),
            state::ubus("zwrt_apn_object", "getAutoApnList", json!({})),
            state::ubus("zwrt_apn_object", "getManuApnList", json!({})),
            state::ubus("zwrt_apn_object", "get_enabled_manu_apn_id", json!({}))
        );
        return match values {
            (Ok(mode), Ok(automatic), Ok(manual), Ok(enabled)) => control_ok(
                action,
                json!({"mode":mode,"automatic":automatic,"manual":manual,"enabled":enabled}),
            ),
            (Err(error), _, _, _)
            | (_, Err(error), _, _)
            | (_, _, Err(error), _)
            | (_, _, _, Err(error)) => control_failed(action, error),
        };
    }
    if action == "client.access" {
        let values = tokio::join!(
            state::ubus(
                "uci",
                "get",
                json!({"config":"wireless","section":"main_2g"})
            ),
            state::ubus(
                "zwrt_router.api",
                "router_lan_access_list",
                json!({"start_id":1,"end_id":64})
            ),
            state::ubus(
                "zwrt_router.api",
                "router_wireless_access_list",
                json!({"start_id":1,"end_id":64})
            )
        );
        return match values {
            (Ok(policy), Ok(lan), Ok(wifi)) => {
                control_ok(action, json!({"policy":policy,"lan":lan,"wifi":wifi}))
            }
            (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => {
                control_failed(action, error)
            }
        };
    }
    match crate::control::execute(action, body.get("params").unwrap_or(&json!({}))).await {
        crate::control::Outcome::Ok(value) => {
            if action == "traffic.set_limit" {
                app.refresh_snapshot().await;
            } else {
                let refresh = app.clone();
                tokio::spawn(async move { refresh.refresh_snapshot().await });
            }
            return control_ok(action, value);
        }
        crate::control::Outcome::Invalid(error) => return invalid_parameter(action, &error),
        crate::control::Outcome::Failed(error) => return control_failed(action, error),
        crate::control::Outcome::NotHandled => {}
    }
    if action == "state.refresh" {
        let refresh = app.clone();
        tokio::spawn(async move { refresh.refresh_snapshot().await });
        return control_ok(action, json!({"queued":true}));
    }
    if action == "state.set_interval" {
        let milliseconds = body
            .get("params")
            .and_then(|value| value.get("milliseconds"))
            .and_then(Value::as_u64);
        let Some(milliseconds) = milliseconds.filter(|value| (500..=5000).contains(value)) else {
            return (StatusCode::BAD_REQUEST,Json(json!({"ok":false,"action":action,"error":{"code":"invalid_parameter","message":"milliseconds must be between 500 and 5000"}}))).into_response();
        };
        app.inner.interval_ms.store(milliseconds, Ordering::Relaxed);
        let refresh = app.clone();
        tokio::spawn(async move { refresh.refresh_snapshot().await });
        return control_ok(action, json!({"sample_interval_ms":milliseconds}));
    }
    if action == "qos.reload" {
        crate::qos::invalidate();
        let refresh = app.clone();
        tokio::spawn(async move { refresh.refresh_snapshot().await });
        return control_ok(action, json!({"queued":true}));
    }
    (
        StatusCode::NOT_FOUND,
        Json(json!({"ok":false,"action":action,"error":{"code":"unknown_action","message":"unsupported control action"}})),
    )
        .into_response()
}

fn control_ok(action: &str, value: Value) -> Response {
    (
        StatusCode::OK,
        Json(json!({"ok":true,"action":action,"result":value})),
    )
        .into_response()
}

fn control_failed(action: &str, error: String) -> Response {
    (
        StatusCode::BAD_GATEWAY,
        Json(json!({"ok":false,"action":action,"error":{"code":"device_call_failed","message":error}})),
    )
        .into_response()
}

fn invalid_parameter(action: &str, message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"ok":false,"action":action,"error":{"code":"invalid_parameter","message":message}})),
    )
        .into_response()
}

async fn readonly_ubus(action: &str, service: &str, method: &str, args: Value) -> Response {
    match state::ubus(service, method, args).await {
        Ok(value) => control_ok(action, value),
        Err(error) => control_failed(action, error),
    }
}
async fn cloud_config_get(State(app): State<App>) -> Json<Value> {
    Json(app.inner.cloud.read().await.public_config())
}

async fn app_task_status(app: &App) -> Value {
    let mut status = app.panel_task_status().await;
    let controls = capability_controls();
    let slots = app
        .inner
        .snapshot
        .read()
        .await
        .fields
        .get("sim")
        .and_then(|sim| sim.get("dual_sim"))
        .and_then(Value::as_i64)
        .unwrap_or(1);
    status["actions"] = json!(
        crate::task_schedule::ACTIONS
            .iter()
            .copied()
            .filter(|action| {
                match *action {
                    "sms.send_scheduled" => controls.contains(&"sms.send_raw"),
                    "sms.forward.device_info" => controls.contains(&"sms.forward.set"),
                    "sim.set_slot" => slots == 2 && controls.contains(action),
                    _ => controls.contains(action),
                }
            })
            .collect::<Vec<_>>()
    );
    status["max_tasks"] = json!(crate::task_schedule::MAX_TASKS);
    status["network_modes"] = if crate::u50_ctl::get().is_some() {
        json!(["WL_AND_5G", "LTE_AND_5G", "Only_5G", "Only_LTE"])
    } else {
        json!([
            "WL_AND_5G",
            "LTE_AND_5G",
            "Only_5G",
            "WCDMA_AND_LTE",
            "Only_LTE",
            "Only_WCDMA"
        ])
    };
    status
}

fn task_app_reply(status: StatusCode, value: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ActivityQuery {
    before: Option<u64>,
    category: Option<String>,
    #[serde(default)]
    failed: bool,
}
async fn activity_get(
    State(app): State<App>,
    headers: HeaderMap,
    Query(q): Query<ActivityQuery>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if q.category
        .as_deref()
        .is_some_and(|c| !["notification", "task", "recovery"].contains(&c))
    {
        return task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error":"invalid_activity_filter"}),
        );
    }
    task_app_reply(
        StatusCode::OK,
        app.inner
            .activity
            .lock()
            .await
            .view(q.before, q.category.as_deref(), q.failed),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivityLevel {
    level: String,
}
async fn activity_level(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<ActivityLevel>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(level) = crate::activity::Level::parse(&body.level) else {
        return task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error":"invalid_activity_level"}),
        );
    };
    let mut journal = app.inner.activity.lock().await;
    match journal.set_level(level) {
        Ok(()) => task_app_reply(StatusCode::OK, journal.view(None, None, false)),
        Err(e) => task_app_reply(StatusCode::INTERNAL_SERVER_ERROR, json!({"error":e})),
    }
}
async fn activity_clear(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !body.as_object().is_some_and(|v| v.is_empty()) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    match app.inner.activity.lock().await.clear() {
        Ok(()) => task_app_reply(StatusCode::OK, json!({"ok":true})),
        Err(e) => task_app_reply(StatusCode::INTERNAL_SERVER_ERROR, json!({"error":e})),
    }
}
async fn recovery_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    task_app_reply(StatusCode::OK, app.inner.recovery.lock().await.view())
}
async fn recovery_check(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !body.as_object().is_some_and(|v| v.is_empty()) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if !app
        .inner
        .recovery
        .lock()
        .await
        .reserve_check(crate::activity::now())
    {
        return task_app_reply(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error":"probe_rate_limited"}),
        );
    }
    // Manual check never feeds recovery counters or executes recovery actions.
    let probe_urls = app.inner.recovery.lock().await.config().probe_urls;
    let online = crate::network_recovery::probe(&probe_urls).await;
    task_app_reply(
        StatusCode::OK,
        json!({"online":online,"checked_at":crate::activity::now()}),
    )
}
async fn recovery_put(
    State(app): State<App>,
    headers: HeaderMap,
    Json(config): Json<crate::network_recovery::Config>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let enabled = config.enabled;
    let mut r = app.inner.recovery.lock().await;
    match r.update(config, crate::activity::now()) {
        Ok(()) => {
            let view = r.view();
            drop(r);
            app.record(
                "recovery",
                if enabled { "enable" } else { "disable" },
                "success",
                "",
                "",
            )
            .await;
            task_app_reply(StatusCode::OK, view)
        }
        Err(e) => task_app_reply(
            if e == "storage_failed" {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                StatusCode::BAD_REQUEST
            },
            json!({"error":e}),
        ),
    }
}
async fn recovery_resume(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !body.as_object().is_some_and(|v| v.is_empty()) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let mut r = app.inner.recovery.lock().await;
    match r.resume(crate::activity::now()) {
        Ok(()) => {
            let view = r.view();
            drop(r);
            app.record("recovery", "resume", "success", "", "").await;
            task_app_reply(StatusCode::OK, view)
        }
        Err(e) => task_app_reply(StatusCode::INTERNAL_SERVER_ERROR, json!({"error":e})),
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct BatteryHistoryQuery {
    range: Option<String>,
    points: Option<usize>,
}
async fn battery_history_get(
    State(app): State<App>,
    Query(q): Query<BatteryHistoryQuery>,
) -> Response {
    let range = q.range.as_deref().unwrap_or("full");
    let points = q.points.unwrap_or(240);
    let live = tokio::task::spawn_blocking(crate::battery_history::read_live)
        .await
        .unwrap_or_default();
    let history = app.inner.battery_history.lock().await;
    match history.query(range, points, live) {
        Ok(body) => task_app_reply(StatusCode::OK, body),
        Err(code) => task_app_reply(StatusCode::BAD_REQUEST, json!({"error": code})),
    }
}

async fn battery_charge_control_get(State(app): State<App>) -> Response {
    let live = tokio::task::spawn_blocking(crate::battery_history::read_live)
        .await
        .unwrap_or_default();
    let mut ctl = app.inner.charge_control.lock().await;
    if live.present {
        let _ = ctl.reconcile(&live, false);
    }
    let snap = ctl.snapshot(&live);
    task_app_reply(StatusCode::OK, snap)
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct HistoryQuery {
    start: Option<String>,
    end: Option<String>,
}
async fn traffic_history_get(
    State(app): State<App>,
    headers: HeaderMap,
    Query(q): Query<HistoryQuery>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if q.start
        .iter()
        .chain(q.end.iter())
        .any(|s| !crate::traffic_history::valid_date(s))
        || matches!((&q.start, &q.end), (Some(a), Some(b)) if a > b)
    {
        return task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error":"invalid_date_range"}),
        );
    }
    let history = app.inner.history.lock().await;
    let days = history.days();
    let oldest = days.first().map(|d| d.date.clone());
    let selected: Vec<_> = days
        .into_iter()
        .filter(|d| {
            q.start.as_ref().is_none_or(|s| &d.date >= s)
                && q.end.as_ref().is_none_or(|s| &d.date <= s)
        })
        .collect();
    task_app_reply(
        StatusCode::OK,
        json!({"days":selected,"device_date":crate::traffic_history::local_date(),
        "oldest_date":oldest,"sample_interval_seconds":300,"max_days":400}),
    )
}
async fn lan_view(app: &App) -> Value {
    app.ensure_u50_fresh().await;
    crate::lan::settings(
        &*app.inner.snapshot.read().await,
        crate::u50_ctl::get().is_some(),
    )
}
async fn lan_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    task_app_reply(StatusCode::OK, lan_view(&app).await)
}
async fn lan_apply(app: &App, action: &str, params: Value) -> Response {
    match crate::control::execute(action, &params).await {
        crate::control::Outcome::Ok(_) => {
            app.refresh_snapshot().await;
            let current = lan_view(app).await;
            if action == "lan.set" {
                let subnet = crate::static_leases::LanSubnet::from_lan_view(&current);
                let mut leases = app.inner.static_leases.lock().await;
                if !leases.is_empty() {
                    let _ = leases.apply_runtime(subnet);
                }
            }
            task_app_reply(
                StatusCode::OK,
                json!({"verified":crate::lan::matches(&params,&current),"settings":current,"changed":true}),
            )
        }
        crate::control::Outcome::Invalid(_) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error":"invalid_lan_settings"}),
        ),
        _ => task_app_reply(StatusCode::BAD_GATEWAY, json!({"error":"lan_apply_failed"})),
    }
}
async fn lan_put(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<crate::lan::Update>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let current = lan_view(&app).await;
    let params = match input.params(&current) {
        Ok(p) => p,
        Err(e) => return task_app_reply(StatusCode::BAD_REQUEST, json!({"error":e})),
    };
    if crate::lan::matches(&params, &current) {
        return task_app_reply(
            StatusCode::OK,
            json!({"verified":true,"settings":current,"changed":false}),
        );
    }
    lan_apply(&app, "lan.set", params).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MtuUpdate {
    mtu: u64,
}
async fn lan_mtu_put(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<MtuUpdate>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !(576..=1500).contains(&input.mtu) {
        return task_app_reply(StatusCode::BAD_REQUEST, json!({"error":"invalid_mtu"}));
    }
    let current = lan_view(&app).await;
    if current["mtu"] == input.mtu {
        return task_app_reply(
            StatusCode::OK,
            json!({"verified":true,"settings":current,"changed":false}),
        );
    }
    lan_apply(&app, "lan.set_mtu", json!({"mtu":input.mtu.to_string()})).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StaticLeaseInput {
    mac: String,
    ip: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StaticLeaseRemoveInput {
    mac: String,
}

async fn lan_static_leases_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let current = lan_view(&app).await;
    let leases = app.inner.static_leases.lock().await;
    task_app_reply(StatusCode::OK, leases.view(&current))
}

async fn lan_static_leases_put(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<StaticLeaseInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let current = lan_view(&app).await;
    let Some(subnet) = crate::static_leases::LanSubnet::from_lan_view(&current) else {
        return task_app_reply(StatusCode::BAD_REQUEST, json!({"error":"lan_unavailable"}));
    };
    if !crate::static_leases::dnsmasq_supported() {
        return task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error":"static_leases_unsupported"}),
        );
    }
    let mut store = app.inner.static_leases.lock().await;
    match store.upsert(&input.mac, &input.ip, &input.name, subnet) {
        Ok((reload, entry)) => {
            let mut reply = store.view(&current);
            if let Some(obj) = reply.as_object_mut() {
                obj.insert("ok".into(), json!(true));
                obj.insert("reload".into(), json!(reload));
                obj.insert("saved".into(), json!(entry));
            }
            task_app_reply(StatusCode::OK, reply)
        }
        Err(code) => {
            let status = if matches!(code, "static_lease_save_failed" | "dnsmasq_apply_failed") {
                StatusCode::BAD_GATEWAY
            } else {
                StatusCode::BAD_REQUEST
            };
            task_app_reply(status, json!({"error": code}))
        }
    }
}

async fn lan_static_leases_remove(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<StaticLeaseRemoveInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let current = lan_view(&app).await;
    let subnet = crate::static_leases::LanSubnet::from_lan_view(&current);
    let mut store = app.inner.static_leases.lock().await;
    match store.remove(&input.mac, subnet) {
        Ok((reload, removed)) => {
            let mut reply = store.view(&current);
            if let Some(obj) = reply.as_object_mut() {
                obj.insert("ok".into(), json!(true));
                obj.insert("reload".into(), json!(reload));
                obj.insert("removed".into(), json!(removed));
            }
            task_app_reply(StatusCode::OK, reply)
        }
        Err(code) => {
            let status = if matches!(code, "static_lease_save_failed" | "dnsmasq_apply_failed") {
                StatusCode::BAD_GATEWAY
            } else {
                StatusCode::BAD_REQUEST
            };
            task_app_reply(status, json!({"error": code}))
        }
    }
}

#[derive(Deserialize)]
struct AdblockRefreshInput {
    #[serde(default)]
    id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdblockTestInput {
    domain: String,
}

async fn adblock_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let store = app.inner.adblock.lock().await;
    task_app_reply(StatusCode::OK, store.full_view())
}

async fn adblock_config_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<crate::adblock::Config>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut store = app.inner.adblock.lock().await;
    match store.update_config(input) {
        Ok(mut view) => {
            if let Some(obj) = view.as_object_mut() {
                obj.insert("ok".into(), json!(true));
            }
            task_app_reply(StatusCode::OK, view)
        }
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "adblock_config_failed", "message": err}),
        ),
    }
}

async fn adblock_subs_refresh_post(
    State(app): State<App>,
    headers: HeaderMap,
    body: Option<Json<AdblockRefreshInput>>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let target_id = body.and_then(|Json(v)| v.id).filter(|s| !s.trim().is_empty());
    let targets = {
        let store = app.inner.adblock.lock().await;
        store.subscriptions_to_refresh(target_id.as_deref())
    };
    if targets.is_empty() {
        let store = app.inner.adblock.lock().await;
        return task_app_reply(StatusCode::OK, store.full_view());
    }
    let mut results = Vec::with_capacity(targets.len());
    for (id, url) in targets {
        let res = crate::adblock::fetch_subscription_text(&url).await;
        results.push((id, res));
    }
    let mut store = app.inner.adblock.lock().await;
    let ok_count = results.iter().filter(|(_, r)| r.is_ok()).count();
    let err_count = results.len() - ok_count;
    let _ = store.save_subscription_downloads(results);
    let mut view = store.full_view();
    if let Some(obj) = view.as_object_mut() {
        obj.insert("ok".into(), json!(err_count == 0));
        obj.insert("refreshed".into(), json!(ok_count));
        obj.insert("failed".into(), json!(err_count));
    }
    task_app_reply(StatusCode::OK, view)
}

async fn adblock_test_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<AdblockTestInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let store = app.inner.adblock.lock().await;
    task_app_reply(StatusCode::OK, store.check_domain(&input.domain))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RepeaterSavedDeleteInput {
    ssid: String,
}

async fn ui_theme_get(State(app): State<App>) -> Response {
    let store = app.inner.ui_theme.lock().await;
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(store.view()),
    )
        .into_response()
}

async fn ui_theme_post(
    State(app): State<App>,
    Json(input): Json<crate::ui_theme::UpdateInput>,
) -> Response {
    let mut store = app.inner.ui_theme.lock().await;
    match store.update(input) {
        Ok(view) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(view),
        )
            .into_response(),
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "ui_theme_failed", "message": err}),
        ),
    }
}

async fn ui_theme_wallpaper_get(State(app): State<App>) -> Response {
    let store = app.inner.ui_theme.lock().await;
    match store.read_wallpaper() {
        Some((bytes, mime)) => (
            StatusCode::OK,
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_str(&mime)
                        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
                ),
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=31536000, immutable"),
                ),
            ],
            bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn ui_theme_wallpaper_post(State(app): State<App>, bytes: axum::body::Bytes) -> Response {
    let mut store = app.inner.ui_theme.lock().await;
    match store.save_wallpaper(&bytes) {
        Ok(view) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(view),
        )
            .into_response(),
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "wallpaper_upload_failed", "message": err}),
        ),
    }
}

async fn powerbank_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let store = app.inner.powerbank.lock().await;
    task_app_reply(StatusCode::OK, store.status_view())
}

async fn powerbank_config_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<crate::u50_powerbank::UpdateInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut store = app.inner.powerbank.lock().await;
    match store.update(input) {
        Ok(mut view) => {
            if let Some(obj) = view.as_object_mut() {
                obj.insert("ok".into(), json!(true));
            }
            task_app_reply(StatusCode::OK, view)
        }
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "powerbank_failed", "message": err}),
        ),
    }
}

async fn wifi_repeater_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let rep = app.inner.wifi_repeater.clone();
    let view = tokio::task::spawn_blocking(move || {
        rep.lock().map(|g| g.status_view()).unwrap_or_else(|_| json!({}))
    })
    .await
    .unwrap_or_else(|_| json!({}));
    task_app_reply(StatusCode::OK, view)
}

async fn wifi_repeater_scan_post(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let rep = app.inner.wifi_repeater.clone();
    let res = tokio::task::spawn_blocking(move || {
        rep.lock()
            .map_err(|_| "repeater lock poisoned".to_owned())
            .and_then(|mut g| g.scan())
    })
    .await
    .unwrap_or_else(|e| Err(format!("scan failed: {e}")));
    match res {
        Ok(view) => task_app_reply(StatusCode::OK, view),
        Err(err) => task_app_reply(
            StatusCode::BAD_GATEWAY,
            json!({"error": "repeater_scan_failed", "message": err}),
        ),
    }
}

async fn wifi_repeater_config_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<crate::wifi_repeater::UpdateInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let rep = app.inner.wifi_repeater.clone();
    let res = tokio::task::spawn_blocking(move || {
        rep.lock()
            .map_err(|_| "repeater lock poisoned".to_owned())
            .and_then(|mut g| g.update(input))
    })
    .await
    .unwrap_or_else(|e| Err(format!("repeater update failed: {e}")));
    match res {
        Ok(mut view) => {
            if let Some(obj) = view.as_object_mut() {
                obj.insert("ok".into(), json!(true));
            }
            task_app_reply(StatusCode::OK, view)
        }
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "repeater_failed", "message": err}),
        ),
    }
}

async fn wifi_repeater_disconnect_post(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let rep = app.inner.wifi_repeater.clone();
    let res = tokio::task::spawn_blocking(move || {
        rep.lock()
            .map_err(|_| "repeater lock poisoned".to_owned())
            .and_then(|mut g| g.disconnect())
    })
    .await
    .unwrap_or_else(|e| Err(format!("repeater disconnect failed: {e}")));
    match res {
        Ok(mut view) => {
            if let Some(obj) = view.as_object_mut() {
                obj.insert("ok".into(), json!(true));
            }
            task_app_reply(StatusCode::OK, view)
        }
        Err(err) => task_app_reply(
            StatusCode::BAD_GATEWAY,
            json!({"error": "repeater_failed", "message": err}),
        ),
    }
}

async fn wifi_repeater_saved_delete_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<RepeaterSavedDeleteInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let rep = app.inner.wifi_repeater.clone();
    let res = tokio::task::spawn_blocking(move || {
        rep.lock()
            .map_err(|_| "repeater lock poisoned".to_owned())
            .and_then(|mut g| g.delete_saved(&input.ssid))
    })
    .await
    .unwrap_or_else(|e| Err(format!("delete saved failed: {e}")));
    match res {
        Ok(view) => task_app_reply(StatusCode::OK, view),
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "repeater_failed", "message": err}),
        ),
    }
}

#[derive(Deserialize)]
struct CatFetchUrlInput {
    url: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    user_agent: Option<String>,
}

#[derive(Deserialize)]
struct CatPresetInstallInput {
    preset_id: String,
    #[serde(default)]
    mirror: Option<String>,
}

#[derive(Deserialize)]
struct CatLitePackInput {
    #[serde(default)]
    mirror: Option<String>,
}

#[derive(Deserialize)]
struct CatDataDeleteInput {
    name: String,
}

#[derive(Deserialize)]
struct CatProxySelectInput {
    group: String,
    name: String,
}

#[derive(Deserialize)]
struct CatProxyDelayInput {
    name: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    timeout: Option<u64>,
}

#[derive(Deserialize)]
struct CatModeInput {
    mode: String,
}

async fn cat_status_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cat = app.inner.cat_keeper.clone();
    let dl = crate::cat_keeper::DownloadState::snapshot(&app.inner.cat_download);
    let mut view = tokio::task::spawn_blocking(move || {
        cat.lock()
            .map(|mut g| g.status_json())
            .unwrap_or_else(|_| json!({}))
    })
    .await
    .unwrap_or_else(|_| json!({}));
    if let Some(obj) = view.as_object_mut() {
        obj.insert("download".into(), json!(dl));
    }
    task_app_reply(StatusCode::OK, view)
}

async fn cat_config_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<crate::cat_keeper::UpdateInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cat = app.inner.cat_keeper.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
        let prev_pid = g.running_pid();
        let view = g.update_config(input)?;
        let new_pid = g.running_pid();
        let restore = if new_pid.is_some() && new_pid != prev_pid {
            let (u, s) = g.controller_endpoint();
            Some((u, s, g.selected_groups()))
        } else {
            None
        };
        Ok::<_, String>((view, restore))
    })
    .await
    .unwrap_or_else(|e| Err(format!("cat update failed: {e}")));
    match res {
        Ok((mut view, restore)) => {
            if let Some((u, s, groups)) = restore {
                tokio::spawn(async move {
                    crate::cat_keeper::restore_selected_groups(&u, &s, &groups).await;
                });
            }
            if let Some(obj) = view.as_object_mut() {
                obj.insert("ok".into(), json!(true));
            }
            task_app_reply(StatusCode::OK, view)
        }
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_failed", "message": err}),
        ),
    }
}

async fn cat_restart_post(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cat = app.inner.cat_keeper.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
        let view = g.restart_core_and_firewall()?;
        let restore = if g.running_pid().is_some() {
            let (u, s) = g.controller_endpoint();
            Some((u, s, g.selected_groups()))
        } else {
            None
        };
        Ok::<_, String>((view, restore))
    })
    .await
    .unwrap_or_else(|e| Err(format!("cat restart failed: {e}")));
    match res {
        Ok((mut view, restore)) => {
            if let Some((u, s, groups)) = restore {
                tokio::spawn(async move {
                    crate::cat_keeper::restore_selected_groups(&u, &s, &groups).await;
                });
            }
            if let Some(obj) = view.as_object_mut() {
                obj.insert("ok".into(), json!(true));
            }
            task_app_reply(StatusCode::OK, view)
        }
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_failed", "message": err}),
        ),
    }
}

async fn cat_core_upload_post(
    State(app): State<App>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cat = app.inner.cat_keeper.clone();
    let data = bytes.to_vec();
    let res = tokio::task::spawn_blocking(move || {
        // Prepare (unpack + validate + optional gzip) BEFORE locking cat_keeper!
        let prepared = crate::cat_keeper::prepare_core_from_bytes(&data)?;
        let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
        g.install_prepared_core(&prepared)
    })
    .await
    .unwrap_or_else(|e| Err(format!("核心安装失败: {e}")));
    match res {
        Ok(view) => task_app_reply(StatusCode::OK, view),
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_core_upload_failed", "message": err}),
        ),
    }
}

async fn cat_core_fetch_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatFetchUrlInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let url = match crate::cat_keeper::validate_http_url(&input.url) {
        Ok(u) if !u.is_empty() => u,
        Ok(_) => {
            return task_app_reply(
                StatusCode::BAD_REQUEST,
                json!({"error": "cat_core_fetch_failed", "message": "下载地址不能为空"}),
            );
        }
        Err(err) => {
            return task_app_reply(
                StatusCode::BAD_REQUEST,
                json!({"error": "cat_core_fetch_failed", "message": err}),
            );
        }
    };
    let dl = app.inner.cat_download.clone();
    let started = match crate::cat_keeper::DownloadState::start(
        &dl,
        "core",
        "自定义链接核心",
        "downloading",
    ) {
        Ok(s) => s,
        Err(err) => {
            return task_app_reply(
                StatusCode::CONFLICT,
                json!({"error": "cat_download_busy", "message": err}),
            );
        }
    };
    let cat = app.inner.cat_keeper.clone();
    let ua = input.user_agent.clone();
    tokio::spawn(async move {
        let tmp = PathBuf::from(format!("/tmp/zwrt-cat-dl-{}", rand::random::<u32>()));
        let dl_res = crate::cat_keeper::download_to_file_with_progress(
            &url,
            &tmp,
            crate::cat_keeper::MAX_CORE_UPLOAD_BYTES,
            ua.as_deref(),
            Some(&dl),
        )
        .await;
        if let Err(err) = dl_res {
            let _ = std::fs::remove_file(&tmp);
            crate::cat_keeper::DownloadState::finish_err(&dl, err);
            return;
        }
        crate::cat_keeper::DownloadState::set_stage(&dl, "installing");
        let tmp_clone = tmp.clone();
        let inst = tokio::task::spawn_blocking(move || {
            let prepared = crate::cat_keeper::prepare_core_from_file(&tmp_clone)?;
            let _ = std::fs::remove_file(&tmp_clone);
            let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
            g.install_prepared_core(&prepared).map(|_| ())
        })
        .await
        .unwrap_or_else(|e| Err(format!("安装任务异常: {e}")));
        let _ = std::fs::remove_file(&tmp);
        match inst {
            Ok(()) => crate::cat_keeper::DownloadState::finish_ok(&dl),
            Err(err) => crate::cat_keeper::DownloadState::finish_err(&dl, err),
        }
    });
    task_app_reply(
        StatusCode::ACCEPTED,
        json!({ "ok": true, "started": true, "download": started }),
    )
}

async fn cat_core_remove_post(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cat = app.inner.cat_keeper.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
        g.remove_core()
    })
    .await
    .unwrap_or_else(|e| Err(format!("删除核心失败: {e}")));
    match res {
        Ok(view) => task_app_reply(StatusCode::OK, view),
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_failed", "message": err}),
        ),
    }
}

async fn cat_core_preset_url_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatPresetInstallInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mirror = input.mirror.as_deref().unwrap_or("auto");
    match crate::cat_keeper::resolve_core_preset_download_url(&input.preset_id, mirror).await {
        Ok((url, filename)) => task_app_reply(
            StatusCode::OK,
            json!({ "ok": true, "url": url, "filename": filename }),
        ),
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_preset_url_failed", "message": err}),
        ),
    }
}

async fn cat_data_preset_url_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatPresetInstallInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mirror = input.mirror.as_deref().unwrap_or("auto");
    match crate::cat_keeper::resolve_data_preset_download_url(&input.preset_id, mirror) {
        Ok((url, filename)) => task_app_reply(
            StatusCode::OK,
            json!({ "ok": true, "url": url, "filename": filename }),
        ),
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_preset_url_failed", "message": err}),
        ),
    }
}

async fn cat_core_install_preset_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatPresetInstallInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let label = match input.preset_id.as_str() {
        "stable_armv7" => "标准核心 ARMv7",
        "alpha_armv7" => "预览核心 ARMv7",
        _ => {
            return task_app_reply(
                StatusCode::BAD_REQUEST,
                json!({"error": "cat_core_preset_failed", "message": "未知的预置核心编号"}),
            );
        }
    };
    let dl = app.inner.cat_download.clone();
    let started = match crate::cat_keeper::DownloadState::start(&dl, "core", label, "resolving") {
        Ok(s) => s,
        Err(err) => {
            return task_app_reply(
                StatusCode::CONFLICT,
                json!({"error": "cat_download_busy", "message": err}),
            );
        }
    };
    let cat = app.inner.cat_keeper.clone();
    let preset_id = input.preset_id.clone();
    let mirror = input.mirror.unwrap_or_else(|| "auto".to_owned());
    tokio::spawn(async move {
        let tmp = PathBuf::from(format!("/tmp/zwrt-cat-dl-{}", rand::random::<u32>()));
        let dl_res = crate::cat_keeper::download_core_preset_to_file(
            &preset_id,
            &mirror,
            &tmp,
            Some(&dl),
        )
        .await;
        if let Err(err) = dl_res {
            let _ = std::fs::remove_file(&tmp);
            crate::cat_keeper::DownloadState::finish_err(&dl, err);
            return;
        }
        crate::cat_keeper::DownloadState::set_stage(&dl, "installing");
        let tmp_clone = tmp.clone();
        let inst = tokio::task::spawn_blocking(move || {
            let prepared = crate::cat_keeper::prepare_core_from_file(&tmp_clone)?;
            let _ = std::fs::remove_file(&tmp_clone);
            let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
            g.install_prepared_core(&prepared).map(|_| ())
        })
        .await
        .unwrap_or_else(|e| Err(format!("安装预置核心异常: {e}")));
        let _ = std::fs::remove_file(&tmp);
        match inst {
            Ok(()) => crate::cat_keeper::DownloadState::finish_ok(&dl),
            Err(err) => crate::cat_keeper::DownloadState::finish_err(&dl, err),
        }
    });
    task_app_reply(
        StatusCode::ACCEPTED,
        json!({ "ok": true, "started": true, "download": started }),
    )
}

async fn cat_data_install_preset_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatPresetInstallInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some((save_name, _)) = crate::cat_keeper::data_preset_spec(&input.preset_id) else {
        return task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_data_preset_failed", "message": "未知的规则数据库预置项"}),
        );
    };
    let dl = app.inner.cat_download.clone();
    let started = match crate::cat_keeper::DownloadState::start(
        &dl,
        "data",
        save_name,
        "downloading",
    ) {
        Ok(s) => s,
        Err(err) => {
            return task_app_reply(
                StatusCode::CONFLICT,
                json!({"error": "cat_download_busy", "message": err}),
            );
        }
    };
    let cat = app.inner.cat_keeper.clone();
    let preset_id = input.preset_id.clone();
    let mirror = input.mirror.unwrap_or_else(|| "auto".to_owned());
    tokio::spawn(async move {
        let dl_res =
            crate::cat_keeper::download_data_preset_with_progress(&preset_id, &mirror, Some(&dl))
                .await;
        let (name, bytes) = match dl_res {
            Ok(v) => v,
            Err(err) => {
                crate::cat_keeper::DownloadState::finish_err(&dl, err);
                return;
            }
        };
        crate::cat_keeper::DownloadState::set_stage(&dl, "installing");
        let saved = tokio::task::spawn_blocking(move || {
            let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
            g.save_data_file(&name, &bytes).map(|_| ())
        })
        .await
        .unwrap_or_else(|e| Err(format!("保存规则数据库失败: {e}")));
        match saved {
            Ok(()) => crate::cat_keeper::DownloadState::finish_ok(&dl),
            Err(err) => crate::cat_keeper::DownloadState::finish_err(&dl, err),
        }
    });
    task_app_reply(
        StatusCode::ACCEPTED,
        json!({ "ok": true, "started": true, "download": started }),
    )
}

async fn cat_data_install_lite_pack_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatLitePackInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let dl = app.inner.cat_download.clone();
    let started = match crate::cat_keeper::DownloadState::start(
        &dl,
        "data",
        "精简规则库三件套",
        "downloading",
    ) {
        Ok(s) => s,
        Err(err) => {
            return task_app_reply(
                StatusCode::CONFLICT,
                json!({"error": "cat_download_busy", "message": err}),
            );
        }
    };
    let cat = app.inner.cat_keeper.clone();
    let mirror = input.mirror.unwrap_or_else(|| "auto".to_owned());
    tokio::spawn(async move {
        let mut downloaded: Vec<(String, Vec<u8>)> = Vec::new();
        for preset_id in crate::cat_keeper::LITE_PACK_PRESET_IDS {
            match crate::cat_keeper::download_data_preset_with_progress(
                preset_id,
                &mirror,
                Some(&dl),
            )
            .await
            {
                Ok(pair) => downloaded.push(pair),
                Err(err) => {
                    crate::cat_keeper::DownloadState::finish_err(&dl, err);
                    return;
                }
            }
        }
        crate::cat_keeper::DownloadState::set_stage(&dl, "installing");
        let saved = tokio::task::spawn_blocking(move || {
            let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
            for (name, bytes) in downloaded {
                g.save_data_file(&name, &bytes)?;
            }
            Ok::<(), String>(())
        })
        .await
        .unwrap_or_else(|e| Err(format!("保存精简三件套失败: {e}")));
        match saved {
            Ok(()) => crate::cat_keeper::DownloadState::finish_ok(&dl),
            Err(err) => crate::cat_keeper::DownloadState::finish_err(&dl, err),
        }
    });
    task_app_reply(
        StatusCode::ACCEPTED,
        json!({ "ok": true, "started": true, "download": started }),
    )
}

async fn cat_subscription_fetch_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatFetchUrlInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let bytes = match crate::cat_keeper::download_bounded(
        &input.url,
        crate::cat_keeper::MAX_YAML_BYTES,
        input.user_agent.as_deref(),
    )
    .await
    {
        Ok(b) => b,
        Err(err) => {
            return task_app_reply(
                StatusCode::BAD_GATEWAY,
                json!({"error": "cat_sub_fetch_failed", "message": err}),
            );
        }
    };
    let cat = app.inner.cat_keeper.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
        let view = g.save_user_yaml(&bytes, Some(input.url), input.name, input.user_agent)?;
        let restore = if g.running_pid().is_some() {
            let (u, s) = g.controller_endpoint();
            Some((u, s, g.selected_groups()))
        } else {
            None
        };
        Ok::<_, String>((view, restore))
    })
    .await
    .unwrap_or_else(|e| Err(format!("保存订阅配置失败: {e}")));
    match res {
        Ok((view, restore)) => {
            if let Some((u, s, groups)) = restore {
                tokio::spawn(async move {
                    crate::cat_keeper::restore_selected_groups(&u, &s, &groups).await;
                });
            }
            task_app_reply(StatusCode::OK, view)
        }
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_sub_fetch_failed", "message": err}),
        ),
    }
}

async fn cat_yaml_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cat = app.inner.cat_keeper.clone();
    let content = tokio::task::spawn_blocking(move || {
        cat.lock()
            .ok()
            .and_then(|g| g.read_user_yaml())
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    task_app_reply(StatusCode::OK, json!({ "content": content }))
}

async fn cat_yaml_upload_post(
    State(app): State<App>,
    headers: HeaderMap,
    bytes: axum::body::Bytes,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cat = app.inner.cat_keeper.clone();
    let data = bytes.to_vec();
    let res = tokio::task::spawn_blocking(move || {
        let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
        let view = g.save_user_yaml(&data, None, None, None)?;
        let restore = if g.running_pid().is_some() {
            let (u, s) = g.controller_endpoint();
            Some((u, s, g.selected_groups()))
        } else {
            None
        };
        Ok::<_, String>((view, restore))
    })
    .await
    .unwrap_or_else(|e| Err(format!("保存 YAML 失败: {e}")));
    match res {
        Ok((view, restore)) => {
            if let Some((u, s, groups)) = restore {
                tokio::spawn(async move {
                    crate::cat_keeper::restore_selected_groups(&u, &s, &groups).await;
                });
            }
            task_app_reply(StatusCode::OK, view)
        }
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_yaml_failed", "message": err}),
        ),
    }
}

async fn cat_data_upload_post(
    State(app): State<App>,
    headers: HeaderMap,
    axum::extract::Path(name): axum::extract::Path<String>,
    bytes: axum::body::Bytes,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cat = app.inner.cat_keeper.clone();
    let data = bytes.to_vec();
    let res = tokio::task::spawn_blocking(move || {
        let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
        g.save_data_file(&name, &data)
    })
    .await
    .unwrap_or_else(|e| Err(format!("上传数据文件失败: {e}")));
    match res {
        Ok(view) => task_app_reply(StatusCode::OK, view),
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_data_failed", "message": err}),
        ),
    }
}

async fn cat_data_fetch_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatFetchUrlInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let name = match input.name.as_deref() {
        Some(n) => match crate::cat_keeper::validate_data_filename(n) {
            Ok(v) => v,
            Err(err) => {
                return task_app_reply(
                    StatusCode::BAD_REQUEST,
                    json!({"error": "cat_data_failed", "message": err}),
                );
            }
        },
        None => {
            return task_app_reply(
                StatusCode::BAD_REQUEST,
                json!({"error": "cat_data_failed", "message": "请指定数据文件名（如 Country.mmdb / geoip.dat）"}),
            );
        }
    };
    let bytes = match crate::cat_keeper::download_bounded(
        &input.url,
        crate::cat_keeper::MAX_DATA_UPLOAD_BYTES,
        input.user_agent.as_deref(),
    )
    .await
    {
        Ok(b) => b,
        Err(err) => {
            return task_app_reply(
                StatusCode::BAD_GATEWAY,
                json!({"error": "cat_data_failed", "message": err}),
            );
        }
    };
    let cat = app.inner.cat_keeper.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
        g.save_data_file(&name, &bytes)
    })
    .await
    .unwrap_or_else(|e| Err(format!("保存数据文件失败: {e}")));
    match res {
        Ok(view) => task_app_reply(StatusCode::OK, view),
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_data_failed", "message": err}),
        ),
    }
}

async fn cat_data_delete_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatDataDeleteInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cat = app.inner.cat_keeper.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut g = cat.lock().map_err(|_| "cat lock poisoned".to_owned())?;
        g.delete_data_file(&input.name)
    })
    .await
    .unwrap_or_else(|e| Err(format!("删除数据文件失败: {e}")));
    match res {
        Ok(view) => task_app_reply(StatusCode::OK, view),
        Err(err) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "cat_data_failed", "message": err}),
        ),
    }
}

async fn cat_proxies_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let endpoint = {
        let Ok(mut g) = app.inner.cat_keeper.lock() else {
            return task_app_reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "cat_failed", "message": "锁异常"}),
            );
        };
        if g.running_pid().is_none() {
            return task_app_reply(StatusCode::OK, json!({"running": false, "proxies": {}}));
        }
        g.controller_endpoint()
    };
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return task_app_reply(
                StatusCode::BAD_GATEWAY,
                json!({"error": "cat_controller_failed", "message": e.to_string()}),
            );
        }
    };
    let resp = client
        .get(format!("{}/proxies", endpoint.0))
        .bearer_auth(&endpoint.1)
        .send()
        .await;
    match resp {
        Ok(r) if r.status().is_success() => match r.bytes().await {
            Ok(raw) => match serde_json::from_slice::<Value>(&raw) {
                Ok(mut v) => {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("running".into(), json!(true));
                    }
                    task_app_reply(StatusCode::OK, v)
                }
                Err(e) => task_app_reply(
                    StatusCode::BAD_GATEWAY,
                    json!({"error": "cat_controller_failed", "message": format!("解析节点列表失败: {e}")}),
                ),
            },
            Err(e) => task_app_reply(
                StatusCode::BAD_GATEWAY,
                json!({"error": "cat_controller_failed", "message": format!("读取节点列表失败: {e}")}),
            ),
        },
        Ok(r) => task_app_reply(
            StatusCode::BAD_GATEWAY,
            json!({"error": "cat_controller_failed", "message": format!("核心控制接口返回 HTTP {}", r.status().as_u16())}),
        ),
        Err(e) => task_app_reply(
            StatusCode::BAD_GATEWAY,
            json!({"error": "cat_controller_failed", "message": format!("无法连接核心控制接口: {e}")}),
        ),
    }
}

async fn cat_proxies_select_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatProxySelectInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let endpoint = {
        let Ok(mut g) = app.inner.cat_keeper.lock() else {
            return task_app_reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "cat_failed", "message": "锁异常"}),
            );
        };
        if g.running_pid().is_none() {
            return task_app_reply(
                StatusCode::BAD_REQUEST,
                json!({"error": "cat_not_running", "message": "养猫核心尚未运行"}),
            );
        }
        g.controller_endpoint()
    };
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return task_app_reply(
                StatusCode::BAD_GATEWAY,
                json!({"error": "cat_controller_failed", "message": e.to_string()}),
            );
        }
    };
    let enc_group = crate::cat_keeper::percent_encode_path_segment(&input.group);
    let body = serde_json::to_vec(&json!({ "name": input.name })).unwrap_or_default();
    let resp = client
        .put(format!("{}/proxies/{enc_group}", endpoint.0))
        .bearer_auth(&endpoint.1)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await;
    match resp {
        Ok(r) if r.status().is_success() => {
            if let Ok(mut g) = app.inner.cat_keeper.lock() {
                let _ = g.remember_group_selection(&input.group, &input.name);
            }
            task_app_reply(StatusCode::OK, json!({"ok": true, "group": input.group, "name": input.name}))
        }
        Ok(r) => {
            let body = r.text().await.unwrap_or_default();
            task_app_reply(
                StatusCode::BAD_REQUEST,
                json!({"error": "cat_select_failed", "message": if body.is_empty() { "切换节点失败".to_owned() } else { body }}),
            )
        }
        Err(e) => task_app_reply(
            StatusCode::BAD_GATEWAY,
            json!({"error": "cat_controller_failed", "message": e.to_string()}),
        ),
    }
}

async fn cat_proxies_delay_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatProxyDelayInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let endpoint = {
        let Ok(mut g) = app.inner.cat_keeper.lock() else {
            return task_app_reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "cat_failed", "message": "锁异常"}),
            );
        };
        if g.running_pid().is_none() {
            return task_app_reply(
                StatusCode::BAD_REQUEST,
                json!({"error": "cat_not_running", "message": "养猫核心尚未运行"}),
            );
        }
        g.controller_endpoint()
    };
    let timeout = input.timeout.unwrap_or(5000).clamp(1000, 15000);
    let test_url = input
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .unwrap_or("https://www.gstatic.com/generate_204");
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout + 2000))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return task_app_reply(
                StatusCode::BAD_GATEWAY,
                json!({"error": "cat_controller_failed", "message": e.to_string()}),
            );
        }
    };
    let enc_name = crate::cat_keeper::percent_encode_path_segment(&input.name);
    let resp = client
        .get(format!("{}/proxies/{enc_name}/delay", endpoint.0))
        .query(&[("timeout", timeout.to_string()), ("url", test_url.to_owned())])
        .bearer_auth(&endpoint.1)
        .send()
        .await;
    match resp {
        Ok(r) if r.status().is_success() => match r.bytes().await {
            Ok(raw) => match serde_json::from_slice::<Value>(&raw) {
                Ok(v) => task_app_reply(StatusCode::OK, v),
                Err(e) => task_app_reply(
                    StatusCode::BAD_GATEWAY,
                    json!({"error": "cat_delay_failed", "message": e.to_string()}),
                ),
            },
            Err(e) => task_app_reply(
                StatusCode::BAD_GATEWAY,
                json!({"error": "cat_delay_failed", "message": e.to_string()}),
            ),
        },
        Ok(r) => {
            let msg = r.text().await.unwrap_or_else(|_| "测速超时".to_owned());
            task_app_reply(
                StatusCode::OK,
                json!({"delay": 0, "error": msg}),
            )
        }
        Err(e) => task_app_reply(
            StatusCode::OK,
            json!({"delay": 0, "error": e.to_string()}),
        ),
    }
}

async fn cat_mode_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<CatModeInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let endpoint = {
        let Ok(mut g) = app.inner.cat_keeper.lock() else {
            return task_app_reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "cat_failed", "message": "锁异常"}),
            );
        };
        if let Err(err) = g.set_rule_mode(&input.mode) {
            return task_app_reply(
                StatusCode::BAD_REQUEST,
                json!({"error": "cat_failed", "message": err}),
            );
        }
        if g.running_pid().is_some() {
            Some(g.controller_endpoint())
        } else {
            None
        }
    };
    if let Some((base, secret)) = endpoint {
        if let Ok(client) = reqwest::Client::builder()
            .timeout(Duration::from_secs(4))
            .build()
        {
            let body = serde_json::to_vec(&json!({ "mode": input.mode })).unwrap_or_default();
            let _ = client
                .patch(format!("{base}/configs"))
                .bearer_auth(&secret)
                .header("Content-Type", "application/json")
                .body(body)
                .send()
                .await;
        }
    }
    let cat = app.inner.cat_keeper.clone();
    let view = tokio::task::spawn_blocking(move || {
        cat.lock()
            .map(|mut g| g.status_json())
            .unwrap_or_else(|_| json!({}))
    })
    .await
    .unwrap_or_else(|_| json!({}));
    task_app_reply(StatusCode::OK, view)
}

async fn cat_logs_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let cat = app.inner.cat_keeper.clone();
    let lines = tokio::task::spawn_blocking(move || {
        cat.lock()
            .map(|g| g.read_recent_logs(150))
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    task_app_reply(StatusCode::OK, json!({ "lines": lines }))
}

#[derive(Deserialize)]
struct BackupRestoreQuery {
    #[serde(default)]
    categories: Option<String>,
    #[serde(default = "backup_default_true")]
    replace_existing: bool,
}

fn backup_default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct BackupResetInput {
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    confirm: String,
}

fn parse_category_csv(raw: Option<&str>) -> Option<std::collections::BTreeSet<crate::config_backup::ConfigCategory>> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    let set: std::collections::BTreeSet<_> = s
        .split(',')
        .filter_map(crate::config_backup::ConfigCategory::from_id)
        .collect();
    if set.is_empty() { None } else { Some(set) }
}

async fn teardown_live_engines_for_reload(app: &App) {
    {
        let cat = app.inner.cat_keeper.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(mut g) = cat.lock() {
                g.stop_runtime_for_reload();
            }
        })
        .await;
    }
    {
        let rep = app.inner.wifi_repeater.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(mut g) = rep.lock() {
                g.stop_runtime_for_reload();
            }
        })
        .await;
    }
    {
        let _ = std::fs::remove_file("/tmp/dnsmasq.d/zwrt-static-leases.conf");
        let mut ab = app.inner.adblock.lock().await;
        ab.teardown_runtime_for_reload();
    }
    {
        let mut ttl = app.inner.ttl.lock().await;
        ttl.teardown_runtime_for_reload();
    }
}

fn schedule_self_restart() {
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(650)).await;
        #[cfg(unix)]
        {
            let has_systemd = std::process::Command::new("systemctl")
                .args(["is-active", "--quiet", "zwrt-datad.service"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if has_systemd {
                std::process::exit(75);
            }
            if let Ok(exe) = std::env::current_exe() {
                let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
                let mut cmd = std::process::Command::new("/bin/sh");
                cmd.args(["-c", "sleep 1; exec \"$@\"", "zwrt-reexec"])
                    .arg(exe)
                    .args(args)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                let _ = cmd.spawn();
            }
        }
        std::process::exit(0);
    });
}

async fn backup_status_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let data_dir = app.inner._data_dir.clone();
    let devui_dir = crate::u50_devui::dir();
    let view = tokio::task::spawn_blocking(move || {
        let devui_opt = devui_dir.is_dir().then_some(devui_dir.as_path());
        crate::config_backup::status_json(&data_dir, devui_opt)
    })
    .await
    .unwrap_or_else(|_| json!({}));
    task_app_reply(StatusCode::OK, view)
}

async fn backup_export_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(selection): Json<crate::config_backup::BackupSelection>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let data_dir = app.inner._data_dir.clone();
    let devui_dir = crate::u50_devui::dir();
    let model = {
        let snap = app.inner.snapshot.read().await;
        snap.fields
            .get("device")
            .and_then(|d| d.get("model"))
            .and_then(Value::as_str)
            .unwrap_or("zwrt")
            .to_owned()
    };
    let app_ver = DatadVersion::default().version.to_owned();
    let res = tokio::task::spawn_blocking(move || {
        let devui_opt = devui_dir.is_dir().then_some(devui_dir.as_path());
        crate::config_backup::export_backup(&data_dir, devui_opt, &selection, &app_ver, &model)
    })
    .await
    .unwrap_or_else(|e| Err(format!("导出任务异常: {e}")));

    match res {
        Ok((gz, count)) => {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let filename = format!("zwrt-datad-backup-{ts}.datadBackup");
            let mut resp = Response::new(axum::body::Body::from(gz));
            *resp.status_mut() = StatusCode::OK;
            let hdrs = resp.headers_mut();
            hdrs.insert(
                axum::http::header::CONTENT_TYPE,
                axum::http::HeaderValue::from_static("application/gzip"),
            );
            if let Ok(val) = axum::http::HeaderValue::from_str(&format!(
                "attachment; filename=\"{filename}\""
            )) {
                hdrs.insert(axum::http::header::CONTENT_DISPOSITION, val);
            }
            if let Ok(val) = axum::http::HeaderValue::from_str(&count.to_string()) {
                hdrs.insert(
                    axum::http::header::HeaderName::from_static("x-backup-entry-count"),
                    val,
                );
            }
            resp
        }
        Err(msg) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"ok": false, "error": {"code": "backup_export_failed", "message": msg}, "message": msg}),
        ),
    }
}

async fn backup_inspect_post(
    State(app): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let raw = body.to_vec();
    let res = tokio::task::spawn_blocking(move || crate::config_backup::inspect_backup(&raw))
        .await
        .unwrap_or_else(|e| Err(format!("解析任务异常: {e}")));
    match res {
        Ok(info) => task_app_reply(StatusCode::OK, json!(info)),
        Err(msg) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"ok": false, "error": {"code": "backup_invalid", "message": msg}, "message": msg}),
        ),
    }
}

async fn backup_restore_post(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<BackupRestoreQuery>,
    body: axum::body::Bytes,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let raw = body.to_vec();
    let allowed = parse_category_csv(query.categories.as_deref());
    let data_dir = app.inner._data_dir.clone();
    let devui_dir = crate::u50_devui::dir();

    // Run ALL non-destructive checks (integrity, matching categories, symlink safety,
    // and 8 MiB storage headroom) BEFORE stopping live engines!
    let precheck = {
        let copy = raw.clone();
        let data_dir_c = data_dir.clone();
        let devui_dir_c = devui_dir.clone();
        let allowed_c = allowed.clone();
        tokio::task::spawn_blocking(move || {
            let devui_opt = devui_dir_c.is_dir().then_some(devui_dir_c.as_path());
            crate::config_backup::preflight_restore(&data_dir_c, devui_opt, &copy, allowed_c.as_ref())
        })
        .await
        .unwrap_or_else(|e| Err(format!("校验任务异常: {e}")))
    };
    if let Err(msg) = precheck {
        return task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"ok": false, "error": {"code": "backup_invalid", "message": msg}, "message": msg}),
        );
    }

    let touches_settings = allowed
        .as_ref()
        .is_none_or(|s| s.contains(&crate::config_backup::ConfigCategory::Settings));
    if touches_settings {
        teardown_live_engines_for_reload(&app).await;
    }

    let replace_existing = query.replace_existing;
    let res = tokio::task::spawn_blocking(move || {
        let devui_opt = devui_dir.is_dir().then_some(devui_dir.as_path());
        crate::config_backup::apply_restore(
            &data_dir,
            devui_opt,
            &raw,
            allowed.as_ref(),
            replace_existing,
        )
    })
    .await
    .unwrap_or_else(|e| Err(format!("恢复任务异常: {e}")));

    match res {
        Ok(summary) => {
            if summary.touched_devui {
                crate::u50_devui::notify_reload();
            }
            schedule_self_restart();
            task_app_reply(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "restarting": true,
                    "restored_count": summary.restored_count,
                    "removed_count": summary.removed_count,
                    "restored_paths": summary.restored_paths,
                    "removed_paths": summary.removed_paths,
                    "message": format!(
                        "已恢复 {} 项配置，后台服务将在 3 秒内自动重启生效",
                        summary.restored_count
                    ),
                }),
            )
        }
        Err(msg) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"ok": false, "error": {"code": "backup_restore_failed", "message": msg}, "message": msg}),
        ),
    }
}

async fn backup_reset_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<BackupResetInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if input.confirm.trim() != "RESET" {
        return task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"ok": false, "error": {"code": "confirm_required", "message": "需要确认重置操作"}, "message": "需要确认重置操作"}),
        );
    }
    let cats: std::collections::BTreeSet<_> = input
        .categories
        .iter()
        .filter_map(|s| crate::config_backup::ConfigCategory::from_id(s))
        .collect();
    if cats.is_empty() {
        return task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"ok": false, "error": {"code": "empty_categories", "message": "请至少选择一项要重置的分类"}, "message": "请至少选择一项要重置的分类"}),
        );
    }
    if cats.contains(&crate::config_backup::ConfigCategory::Settings) {
        teardown_live_engines_for_reload(&app).await;
    }

    let data_dir = app.inner._data_dir.clone();
    let devui_dir = crate::u50_devui::dir();
    let res = tokio::task::spawn_blocking(move || {
        let devui_opt = devui_dir.is_dir().then_some(devui_dir.as_path());
        crate::config_backup::apply_reset(&data_dir, devui_opt, &cats)
    })
    .await
    .unwrap_or_else(|e| Err(format!("重置任务异常: {e}")));

    match res {
        Ok(summary) => {
            if summary.touched_devui {
                crate::u50_devui::notify_reload();
            }
            schedule_self_restart();
            task_app_reply(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "restarting": true,
                    "removed_count": summary.removed_count,
                    "removed_paths": summary.removed_paths,
                    "message": format!(
                        "已重置 {} 项配置，后台服务将在 3 秒内自动重启恢复默认",
                        summary.removed_count
                    ),
                }),
            )
        }
        Err(msg) => task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"ok": false, "error": {"code": "backup_reset_failed", "message": msg}, "message": msg}),
        ),
    }
}

async fn tasks_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    task_app_reply(StatusCode::OK, app_task_status(&app).await)
}

async fn tasks_put(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<TaskInput>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let status = app_task_status(&app).await;
    if !status["actions"]
        .as_array()
        .is_some_and(|actions| actions.iter().any(|a| a == &input.action))
        || input.action == "network.set_mode"
            && !status["network_modes"]
                .as_array()
                .is_some_and(|modes| modes.iter().any(|mode| mode == &input.params["mode"]))
    {
        return task_app_reply(
            StatusCode::BAD_REQUEST,
            json!({"error":"unsupported_task_action"}),
        );
    }
    match app.panel_task_upsert(input).await {
        Ok(_) => task_app_reply(StatusCode::OK, app_task_status(&app).await),
        Err(error) => task_app_reply(
            if error == "task_storage_failed" {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                StatusCode::BAD_REQUEST
            },
            json!({"error":error}),
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveTask {
    id: String,
}

async fn tasks_remove(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<RemoveTask>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match app.panel_task_remove(&input.id).await {
        Ok(_) => task_app_reply(StatusCode::OK, app_task_status(&app).await),
        Err(error) => task_app_reply(
            if error == "task_storage_failed" {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                StatusCode::BAD_REQUEST
            },
            json!({"error":error}),
        ),
    }
}
// These routes require a token on BOTH listeners; the existing loopback-only
// /cloud/* management API and NMS remote control permissions remain unchanged.
async fn sms_forward_config_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let config = app.inner.sms_forward.lock().await.app_config();
    let status = app.panel_sms_forward_status().await;
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(json!({"config":config,"status":status})),
    )
        .into_response()
}

async fn sms_forward_status_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(app.panel_sms_forward_status().await).into_response()
}

async fn sms_forward_config_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<SmsForwardUpdate>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match app.panel_sms_forward_update(input).await {
        Ok(status) => Json(status).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({"error":error}))).into_response(),
    }
}

async fn sms_forward_test_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !input.as_object().is_some_and(Map::is_empty) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_test_params"})),
        )
            .into_response();
    }
    match app.panel_sms_forward_test().await {
        Ok(status) => Json(status).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({"error":error}))).into_response(),
    }
}

async fn cloud_app_config_get(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(app.inner.cloud.read().await.public_config()).into_response()
}
async fn cloud_app_status(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(app.inner.cloud.read().await.status()).into_response()
}
async fn cloud_app_config_post(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<crate::cloud::AppUpdate>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match app.inner.cloud.write().await.app_update(input) {
        Ok(value) => Json(value).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({"error":error}))).into_response(),
    }
}
async fn cloud_app_quick_connect(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<crate::cloud::QuickConnect>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let snapshot = app.snapshot().await;
    match app
        .inner
        .cloud
        .write()
        .await
        .app_quick_connect(input, &snapshot)
    {
        Ok(value) => Json(value).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({"error":error}))).into_response(),
    }
}
async fn cloud_status(State(app): State<App>) -> Json<Value> {
    Json(app.inner.cloud.read().await.status())
}
async fn cloud_config_post(State(app): State<App>, Json(update): Json<CloudUpdate>) -> Response {
    match app.inner.cloud.write().await.update(update) {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({"error":error}))).into_response(),
    }
}
async fn cloud_quick_connect(
    State(app): State<App>,
    Json(input): Json<crate::cloud::QuickConnect>,
) -> Response {
    let snapshot = app.snapshot().await;
    match app
        .inner
        .cloud
        .write()
        .await
        .quick_connect(input, &snapshot)
    {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({"error":error}))).into_response(),
    }
}
// App routes require a header credential even on the loopback listener.
// Status uses a published snapshot so downloads never block progress polling.
async fn ota_app_status(State(app): State<App>, headers: HeaderMap) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Ok(mut manager) = app.inner.ota.try_lock() {
        manager.reconcile_install_result();
    }
    task_app_reply(StatusCode::OK, app.inner.ota_view.borrow().clone())
}
async fn ota_app_config(
    State(app): State<App>,
    headers: HeaderMap,
    Json(config): Json<OtaConfig>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(mut manager) = app.inner.ota.try_lock() else {
        return ota_app_busy();
    };
    match manager.update_config(config) {
        Ok(_) => task_app_reply(StatusCode::OK, app.inner.ota_view.borrow().clone()),
        Err(error) => task_app_reply(StatusCode::BAD_REQUEST, json!({"error":error})),
    }
}
fn ota_app_busy() -> Response {
    task_app_reply(StatusCode::CONFLICT, json!({"error":"更新任务正在运行"}))
}
async fn ota_app_check(
    State(app): State<App>,
    headers: HeaderMap,
    Json(_): Json<serde_json::Map<String, Value>>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    {
        let Ok(mut manager) = app.inner.ota.try_lock() else {
            return ota_app_busy();
        };
        if manager.begin_requested_update().is_err() {
            return ota_app_busy();
        }
    }
    tokio::spawn(async move {
        let mut manager = app.inner.ota.lock().await;
        let _ = manager.check().await;
        manager.finish_update();
    });
    task_app_reply(StatusCode::ACCEPTED, json!({"started":true}))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OtaApproval {
    candidate_id: String,
}
async fn ota_app_install(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<OtaApproval>,
) -> Response {
    if !webshell_auth(&app, &headers, false).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let candidate = {
        let Ok(mut manager) = app.inner.ota.try_lock() else {
            return ota_app_busy();
        };
        let candidate = match manager.approved_candidate(&input.candidate_id) {
            Ok(c) => c,
            Err(error) => return task_app_reply(StatusCode::CONFLICT, json!({"error":error})),
        };
        if manager.begin_update().is_err() {
            return ota_app_busy();
        }
        candidate
    };
    tokio::spawn(async move {
        app.ensure_u50_fresh().await;
        let snapshot = serde_json::to_value(app.snapshot().await).unwrap_or(Value::Null);
        let mut manager = app.inner.ota.lock().await;
        if let Err(error) = manager.install(&candidate, &snapshot, true).await {
            manager.fail(Some(&candidate), error);
        }
        manager.finish_update();
    });
    task_app_reply(StatusCode::ACCEPTED, json!({"started":true}))
}

async fn ota_config_get(State(app): State<App>) -> Json<Value> {
    Json(app.inner.ota.lock().await.config_json())
}
async fn ota_status(State(app): State<App>) -> Json<Value> {
    Json(app.inner.ota.lock().await.status_json())
}
async fn ota_config_post(
    State(app): State<App>,
    payload: Result<Json<OtaConfig>, JsonRejection>,
) -> Response {
    let Json(config) = match payload {
        Ok(value) => value,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"success":false,"error":"配置格式无效"})),
            )
                .into_response();
        }
    };
    match app.inner.ota.lock().await.update_config(config) {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"success":false,"error":error})),
        )
            .into_response(),
    }
}
async fn ota_check(State(app): State<App>) -> Response {
    let mut manager = app.inner.ota.lock().await;
    match manager.check().await {
        Ok(candidate) => (
            StatusCode::OK,
            Json(json!({"success":true,"has_update":ota::has_update(&candidate),"manifest":candidate.manifest,"source":ota::source_name(&candidate.base_url)})),
        )
            .into_response(),
        Err(error) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"success":false,"error":error})),
        )
            .into_response(),
    }
}
async fn ota_update(State(app): State<App>) -> Response {
    {
        let mut manager = app.inner.ota.lock().await;
        if let Err(error) = manager.begin_update() {
            return (
                StatusCode::CONFLICT,
                Json(json!({"success":false,"error":error})),
            )
                .into_response();
        }
    }
    let task = app.clone();
    tokio::spawn(async move {
        task.ensure_u50_fresh().await;
        let snapshot = serde_json::to_value(task.snapshot().await).unwrap_or(Value::Null);
        let mut manager = task.inner.ota.lock().await;
        match manager.check().await {
            Ok(candidate) if !ota::has_update(&candidate) => {
                manager.fail(Some(&candidate), "当前已是最新版本".into());
            }
            Ok(candidate) => match manager.install(&candidate, &snapshot, true).await {
                Ok(()) => {}
                Err(error) => {
                    manager.fail(Some(&candidate), error);
                }
            },
            Err(error) => manager.fail(None, error),
        }
        manager.finish_update();
    });
    (
        StatusCode::ACCEPTED,
        Json(json!({"success":true,"status":"started"})),
    )
        .into_response()
}
async fn ttl_get(State(app): State<App>) -> Response {
    let view = app.inner.ttl.lock().await.view();
    (StatusCode::OK, Json(view)).into_response()
}

async fn ttl_post(
    State(app): State<App>,
    Json(cfg): Json<crate::ttl::TtlConfig>,
) -> Response {
    let mut guard = app.inner.ttl.lock().await;
    match guard.update(cfg) {
        Ok(view) => (StatusCode::OK, Json(view)).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": error})),
        )
            .into_response(),
    }
}

async fn cpu_tune_get(State(app): State<App>) -> Response {
    let view = app.inner.cpu_tune.lock().await.view();
    (StatusCode::OK, Json(view)).into_response()
}

async fn cpu_tune_post(
    State(app): State<App>,
    Json(cfg): Json<crate::cpu_tune::CpuTuneConfig>,
) -> Response {
    let mut guard = app.inner.cpu_tune.lock().await;
    match guard.apply(cfg) {
        Ok(view) => (StatusCode::OK, Json(view)).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": error})),
        )
            .into_response(),
    }
}

async fn cpu_tune_reset_post(State(app): State<App>) -> Response {
    let mut guard = app.inner.cpu_tune.lock().await;
    match guard.reset() {
        Ok(view) => (StatusCode::OK, Json(view)).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": error})),
        )
            .into_response(),
    }
}

fn result(value: Result<Value, String>) -> Response {
    match value {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({"ok":false,"error":e}))).into_response(),
    }
}
async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
    crate::cooling::shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    #[tokio::test]
    async fn signal_stream_preserves_frames_without_per_packet_auth_and_releases_slot() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let mut producer = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (consumer, _) = listener.accept().await.unwrap();
        let slots = Arc::new(Semaphore::new(1));
        let permit = slots.clone().acquire_owned().await.unwrap();
        let validations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = validations.clone();
        let mut body = Box::pin(signal_body(consumer, permit, move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::future::ready(true)
        }));
        let frame = [4, 0, 0, 0, 0x21, 0xb8, 0, 0, 1, 2, 3, 4];
        // Real TCP with many records: auth runs at connection/time boundaries,
        // never once per record. HTTP chunk boundaries may split DIAG frames.
        for _ in 0..100 {
            producer.write_all(&frame).await.unwrap();
            let mut received = Vec::new();
            while received.len() < frame.len() {
                received.extend(
                    tokio::time::timeout(Duration::from_secs(2), body.next())
                        .await
                        .unwrap()
                        .unwrap()
                        .unwrap(),
                );
            }
            assert_eq!(received, frame);
        }
        assert_eq!(validations.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert_eq!(slots.available_permits(), 0);
        drop(body);
        assert_eq!(slots.available_permits(), 1);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), producer.read(&mut [0]))
                .await
                .unwrap()
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn signal_stream_closes_when_token_becomes_invalid_even_while_idle() {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let _producer = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (consumer, _) = listener.accept().await.unwrap();
        let slots = Arc::new(Semaphore::new(1));
        let permit = slots.clone().acquire_owned().await.unwrap();
        let mut body = Box::pin(signal_body(consumer, permit, || std::future::ready(false)));
        assert!(
            tokio::time::timeout(Duration::from_secs(13), body.next())
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(slots.available_permits(), 1);
    }

    #[test]
    fn cors_origins_are_limited_to_the_local_network() {
        for allowed in [
            "http://192.168.0.2:2333",
            "https://10.1.2.3",
            "http://172.16.5.9:8080",
            "http://100.64.1.1",
            "http://127.0.0.1:2333",
            "http://[::1]:2333",
            "http://[fd00::5]",
            "http://router",
            "http://zte.lan",
            "http://ufi.local:2333",
            "http://localhost:3000",
        ] {
            assert!(cors_origin_allowed(allowed), "{allowed}");
        }
        for denied in [
            "null",
            "",
            "https://evil.example.com",
            "http://8.8.8.8",
            "http://[2001:4860::1]",
            "https://nms.ericsfj.com",
            "http://192.168.0.2:2333/path",
            "http://user@192.168.0.2",
            "ftp://192.168.0.2",
            "file://",
        ] {
            assert!(!cors_origin_allowed(denied), "{denied}");
        }
    }

    use std::collections::HashSet;
    #[test]
    fn version_shape() {
        let v = serde_json::to_value(DatadVersion::default()).unwrap();
        assert_eq!(v["name"], "zwrt-datad");
    }

    #[test]
    fn capability_controls_match_complete_legacy_count() {
        let controls = capability_controls();
        assert_eq!(controls.len(), 105);
        assert_eq!(controls.iter().copied().collect::<HashSet<_>>().len(), 105);
        for action in [
            "hosts.status",
            "hosts.save",
            "hosts.restore",
            "adblock.status",
            "adblock.set_enabled",
            "wifi_repeater.status",
            "wifi_repeater.scan",
            "wifi_repeater.set",
            "wifi_repeater.disconnect",
            "cat.status",
            "cat.set",
            "cat.mode",
            "cat.proxies",
            "cat.select",
        ] {
            assert!(controls.contains(&action));
        }
    }

    #[test]
    fn missing_static_token_never_disables_lan_authentication() {
        assert!(!static_token_valid(None, None));
        assert!(!static_token_valid(None, Some("anything")));
        assert!(static_token_valid(Some("secret"), Some("secret")));
        assert!(!static_token_valid(Some("secret"), Some("wrong")));
    }

    #[test]
    fn nv_imei_roundtrip_and_validation() {
        let imei = "861234567890123";
        let cfg = build_nvconfig_imei(imei).unwrap();
        assert_eq!(
            cfg,
            "[NV_SYS0]\nset=1\ntype=2\nnvcode=550\nlen=9\npar=0x08,0x8A,0x16,0x32,0x54,0x76,0x98,0x10,0x32\n"
        );
        let mut raw = [0u8; 133];
        raw[0] = 0x26;
        raw[1] = 0x26;
        raw[2] = 0x02;
        raw[3..12].copy_from_slice(&[0x08, 0x8A, 0x16, 0x32, 0x54, 0x76, 0x98, 0x10, 0x32]);
        let hex: String = raw.iter().map(|b| format!("{b:02X}")).collect();
        let decoded = decode_imei_from_nv550(&json!({
            "encoding": "hex",
            "bytes": 133,
            "hex": hex,
        }));
        assert_eq!(decoded.as_deref(), Some(imei));
        assert!(build_nvconfig_imei("000000000000000").is_err());
        assert!(build_nvconfig_imei("12345").is_err());
    }

    #[test]
    fn lan_listener_rejects_public_sources() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.0.1",
            "100.64.0.1",
            "100.127.255.254",
            "169.254.1.1",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:192.168.0.1",
        ] {
            assert!(lan_source_allowed(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.255.255",
            "172.32.0.1",
            "2001:4860:4860::8888",
        ] {
            assert!(!lan_source_allowed(ip.parse().unwrap()), "{ip}");
        }
    }
}
