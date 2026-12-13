//! Multi-stream HTTP speedtest engine compatible with "跑满了吗" (`SPEED_TEST_CONFIG` v2)
//! profiles, plus single-URL WAN download testing and server-side profile storage.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::Mutex,
    task::{JoinHandle, JoinSet},
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

pub const SPEED_CONFIG_FORMAT: &str = "SPEED_TEST_CONFIG";
const PROFILES_FILE: &str = "full-speed-profiles.json";
const MAX_PROFILES: usize = 32;
const MAX_ENDPOINTS_PER_DIR: usize = 16;
const MAX_WORKERS_PER_DIR: usize = 4;
const MAX_SAMPLES: usize = 72;
const UPLOAD_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedEndpoint {
    pub url: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedProfile {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub download_urls: Vec<String>,
    #[serde(default)]
    pub upload_urls: Vec<String>,
    #[serde(default)]
    pub download_endpoints: Vec<SpeedEndpoint>,
    #[serde(default)]
    pub upload_endpoints: Vec<SpeedEndpoint>,
}

impl SpeedProfile {
    pub fn normalized(&self) -> Self {
        let raw_down: Vec<SpeedEndpoint> = if !self.download_endpoints.is_empty() {
            self.download_endpoints.clone()
        } else {
            self.download_urls
                .iter()
                .map(|url| SpeedEndpoint {
                    url: url.clone(),
                    method: String::new(),
                    headers: BTreeMap::new(),
                })
                .collect()
        };
        let raw_up: Vec<SpeedEndpoint> = if !self.upload_endpoints.is_empty() {
            self.upload_endpoints.clone()
        } else {
            self.upload_urls
                .iter()
                .map(|url| SpeedEndpoint {
                    url: url.clone(),
                    method: String::new(),
                    headers: BTreeMap::new(),
                })
                .collect()
        };
        let clean = |list: Vec<SpeedEndpoint>| -> Vec<SpeedEndpoint> {
            list.into_iter()
                .filter_map(|ep| {
                    let url = validate_speed_url(&ep.url).ok()?;
                    let method = ep.method.trim().to_ascii_uppercase();
                    let method = match method.as_str() {
                        "GET" | "POST" | "PUT" | "PATCH" => method,
                        _ => String::new(),
                    };
                    let mut headers = BTreeMap::new();
                    for (k, v) in ep.headers {
                        let key = k.trim();
                        if key.is_empty()
                            || key.len() > 64
                            || v.len() > 512
                            || key.chars().any(char::is_control)
                            || v.chars().any(char::is_control)
                        {
                            continue;
                        }
                        headers.insert(key.to_owned(), v.trim().to_owned());
                        if headers.len() >= 12 {
                            break;
                        }
                    }
                    Some(SpeedEndpoint {
                        url,
                        method,
                        headers,
                    })
                })
                .take(MAX_ENDPOINTS_PER_DIR)
                .collect()
        };
        let down = clean(raw_down);
        let up = clean(raw_up);
        let name: String = self
            .name
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .trim()
            .chars()
            .take(64)
            .collect();
        Self {
            id: self.id,
            name: if name.is_empty() {
                format!("配置 {}", self.id)
            } else {
                name
            },
            download_urls: down.iter().map(|e| e.url.clone()).collect(),
            upload_urls: up.iter().map(|e| e.url.clone()).collect(),
            download_endpoints: down,
            upload_endpoints: up,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedProfilesConfig {
    #[serde(default = "default_format")]
    pub format: String,
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_selected_id")]
    pub selected_profile_id: u32,
    #[serde(default)]
    pub profiles: Vec<SpeedProfile>,
}

fn default_format() -> String {
    SPEED_CONFIG_FORMAT.to_owned()
}
fn default_version() -> u32 {
    2
}
fn default_selected_id() -> u32 {
    1
}

impl Default for SpeedProfilesConfig {
    fn default() -> Self {
        Self {
            format: default_format(),
            version: default_version(),
            selected_profile_id: 0,
            profiles: Vec::new(),
        }
    }
}

pub fn validate_speed_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 {
        return Err("测速地址长度无效");
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| "测速地址格式无效")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("测速地址仅支持 http:// 或 https://");
    }
    let Some(host) = parsed.host_str() else {
        return Err("测速地址缺少主机名");
    };
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".local") {
        return Err("不允许测速本机地址");
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        let forbidden = match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_multicast()
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
        if forbidden {
            return Err("不允许测速本机或链路本地地址");
        }
    }
    Ok(trimmed.to_owned())
}

pub fn sanitize_profiles_config(raw: SpeedProfilesConfig) -> Result<SpeedProfilesConfig, String> {
    if !raw.format.trim().is_empty()
        && !raw
            .format
            .to_ascii_uppercase()
            .contains(SPEED_CONFIG_FORMAT)
    {
        return Err("不是有效的「跑满了吗」测速配置文件".into());
    }
    let mut seen = HashSet::new();
    let mut profiles = Vec::new();
    for p in raw.profiles {
        if p.id == 0 || !seen.insert(p.id) {
            continue;
        }
        let norm = p.normalized();
        if norm.download_endpoints.is_empty() && norm.upload_endpoints.is_empty() {
            continue;
        }
        profiles.push(norm);
        if profiles.len() >= MAX_PROFILES {
            break;
        }
    }
    let selected = if profiles.iter().any(|p| p.id == raw.selected_profile_id) {
        raw.selected_profile_id
    } else {
        profiles.first().map(|p| p.id).unwrap_or(0)
    };
    Ok(SpeedProfilesConfig {
        format: SPEED_CONFIG_FORMAT.to_owned(),
        version: 2,
        selected_profile_id: selected,
        profiles,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FullSpeedMode {
    Download,
    Upload,
    Bidirectional,
}

#[derive(Clone, Debug, Serialize)]
pub struct FullSpeedSample {
    pub elapsed_ms: u64,
    pub download_bytes: u64,
    pub upload_bytes: u64,
    pub download_bps: f64,
    pub upload_bps: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RunStatus {
    pub running: bool,
    pub state: &'static str,
    pub mode: FullSpeedMode,
    pub profile_id: u32,
    pub profile_name: String,
    pub duration_ms: u64,
    pub unlimited: bool,
    pub elapsed_ms: u64,
    pub download_bytes: u64,
    pub upload_bytes: u64,
    pub download_bps: f64,
    pub upload_bps: f64,
    pub avg_download_bps: f64,
    pub avg_upload_bps: f64,
    pub samples: Vec<FullSpeedSample>,
    pub errors: Vec<String>,
}

impl Default for RunStatus {
    fn default() -> Self {
        Self {
            running: false,
            state: "idle",
            mode: FullSpeedMode::Download,
            profile_id: 0,
            profile_name: String::new(),
            duration_ms: 30_000,
            unlimited: false,
            elapsed_ms: 0,
            download_bytes: 0,
            upload_bytes: 0,
            download_bps: 0.0,
            upload_bps: 0.0,
            avg_download_bps: 0.0,
            avg_upload_bps: 0.0,
            samples: Vec::new(),
            errors: Vec::new(),
        }
    }
}

pub struct FullSpeedManager {
    path: PathBuf,
    config: SpeedProfilesConfig,
    status: RunStatus,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
    task: Option<JoinHandle<()>>,
}

impl FullSpeedManager {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(PROFILES_FILE);
        let config = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<SpeedProfilesConfig>(&s).ok())
            .and_then(|c| sanitize_profiles_config(c).ok())
            .unwrap_or_default();
        Self {
            path,
            config,
            status: RunStatus::default(),
            generation: 0,
            cancel: None,
            task: None,
        }
    }

    pub fn profiles(&self) -> &SpeedProfilesConfig {
        &self.config
    }

    pub fn save_profiles(&mut self, incoming: SpeedProfilesConfig) -> Result<SpeedProfilesConfig, String> {
        let clean = sanitize_profiles_config(incoming)?;
        let body = serde_json::to_vec_pretty(&clean)
            .map_err(|e| format!("序列化测速配置失败: {e}"))?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {e}"))?;
        }
        let tmp = self.path.with_extension("tmp");
        fs::write(&tmp, &body).map_err(|e| format!("写入配置失败: {e}"))?;
        #[cfg(unix)]
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        fs::rename(&tmp, &self.path).map_err(|e| format!("保存配置失败: {e}"))?;
        self.config = clean.clone();
        Ok(clean)
    }

    pub fn status_view(&self) -> Value {
        json!({
            "config": self.config,
            "run": self.status,
        })
    }

    pub async fn stop(shared: Arc<Mutex<Self>>) -> Value {
        let (cancel, task) = {
            let mut g = shared.lock().await;
            g.generation = g.generation.wrapping_add(1);
            if g.status.running {
                g.status.running = false;
                g.status.state = "stopped";
            }
            (g.cancel.take(), g.task.take())
        };
        if let Some(flag) = cancel {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = task {
            handle.abort();
            let _ = handle.await;
        }
        shared.lock().await.status_view()
    }

    pub async fn start(
        shared: Arc<Mutex<Self>>,
        profile: SpeedProfile,
        mode: FullSpeedMode,
        duration_ms: u64,
        unlimited: bool,
    ) -> Result<Value, String> {
        let norm = profile.normalized();
        if mode != FullSpeedMode::Upload && norm.download_endpoints.is_empty() {
            return Err("当前配置没有可用的下载测速地址".into());
        }
        if mode != FullSpeedMode::Download && norm.upload_endpoints.is_empty() {
            return Err("当前配置没有可用的上传测速地址".into());
        }
        let clamped_ms = if unlimited {
            0
        } else {
            duration_ms.clamp(5_000, 300_000)
        };

        // Stop any previous run first.
        let _ = Self::stop(shared.clone()).await;

        let cancel = Arc::new(AtomicBool::new(false));
        let run_gen = {
            let mut g = shared.lock().await;
            g.generation = g.generation.wrapping_add(1);
            let run_gen = g.generation;
            g.cancel = Some(cancel.clone());
            g.status = RunStatus {
                running: true,
                state: "running",
                mode,
                profile_id: norm.id,
                profile_name: norm.name.clone(),
                duration_ms: clamped_ms,
                unlimited,
                elapsed_ms: 0,
                download_bytes: 0,
                upload_bytes: 0,
                download_bps: 0.0,
                upload_bps: 0.0,
                avg_download_bps: 0.0,
                avg_upload_bps: 0.0,
                samples: Vec::new(),
                errors: Vec::new(),
            };
            run_gen
        };

        let shared_bg = shared.clone();
        let handle = tokio::spawn(async move {
            run_speedtest_job(shared_bg, run_gen, norm, mode, clamped_ms, unlimited, cancel).await;
        });
        {
            let mut g = shared.lock().await;
            if g.generation == run_gen {
                g.task = Some(handle);
            } else {
                handle.abort();
            }
        }
        Ok(shared.lock().await.status_view())
    }
}

fn build_request(
    client: &reqwest::Client,
    ep: &SpeedEndpoint,
    is_upload: bool,
) -> Result<reqwest::RequestBuilder, String> {
    let method_str = if ep.method.is_empty() {
        if is_upload { "POST" } else { "GET" }
    } else {
        ep.method.as_str()
    };
    let method = reqwest::Method::from_bytes(method_str.as_bytes())
        .map_err(|_| "无效请求方法".to_owned())?;
    let mut req = client.request(method, &ep.url);
    for (k, v) in &ep.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    Ok(req)
}

async fn run_speedtest_job(
    shared: Arc<Mutex<FullSpeedManager>>,
    run_gen: u64,
    profile: SpeedProfile,
    mode: FullSpeedMode,
    duration_ms: u64,
    unlimited: bool,
    cancel: Arc<AtomicBool>,
) {
    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .pool_max_idle_per_host(MAX_WORKERS_PER_DIR * 2)
        .user_agent("zwrt-datad-speedtest/1.0")
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            let mut g = shared.lock().await;
            if g.generation == run_gen {
                g.status.running = false;
                g.status.state = "error";
                g.status.errors.push(format!("初始化 HTTP 客户端失败: {e}"));
            }
            return;
        }
    };

    let started = Instant::now();
    let deadline = if unlimited {
        None
    } else {
        Some(started + Duration::from_millis(duration_ms))
    };
    let down_bytes = Arc::new(AtomicU64::new(0));
    let up_bytes = Arc::new(AtomicU64::new(0));
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));

    // Periodic 250ms sampler task.
    let sampler_shared = shared.clone();
    let sampler_cancel = cancel.clone();
    let sampler_down = down_bytes.clone();
    let sampler_up = up_bytes.clone();
    let sampler = tokio::spawn(async move {
        let mut last_down = 0u64;
        let mut last_up = 0u64;
        let mut last_at = started;
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if sampler_cancel.load(Ordering::Relaxed) {
                break;
            }
            if let Some(dl) = deadline
                && Instant::now() >= dl
            {
                break;
            }
            let now = Instant::now();
            let cur_down = sampler_down.load(Ordering::Relaxed);
            let cur_up = sampler_up.load(Ordering::Relaxed);
            let dt = now.duration_since(last_at).as_secs_f64().max(0.05);
            let elapsed_ms = now.duration_since(started).as_millis() as u64;
            let elapsed_s = (elapsed_ms as f64 / 1000.0).max(0.05);
            let dl_bps = (cur_down.saturating_sub(last_down)) as f64 / dt;
            let ul_bps = (cur_up.saturating_sub(last_up)) as f64 / dt;
            last_down = cur_down;
            last_up = cur_up;
            last_at = now;

            let mut g = sampler_shared.lock().await;
            if g.generation != run_gen {
                break;
            }
            g.status.elapsed_ms = elapsed_ms;
            g.status.download_bytes = cur_down;
            g.status.upload_bytes = cur_up;
            g.status.download_bps = dl_bps;
            g.status.upload_bps = ul_bps;
            g.status.avg_download_bps = cur_down as f64 / elapsed_s;
            g.status.avg_upload_bps = cur_up as f64 / elapsed_s;
            if g.status.samples.len() >= MAX_SAMPLES {
                g.status.samples.remove(0);
            }
            g.status.samples.push(FullSpeedSample {
                elapsed_ms,
                download_bytes: cur_down,
                upload_bytes: cur_up,
                download_bps: dl_bps,
                upload_bps: ul_bps,
            });
        }
    });

    let mut workers = JoinSet::new();
    if mode != FullSpeedMode::Upload {
        let eps = Arc::new(profile.download_endpoints.clone());
        let idx = Arc::new(AtomicUsize::new(0));
        let count = eps.len().clamp(1, MAX_WORKERS_PER_DIR);
        for _ in 0..count {
            let client = client.clone();
            let eps = eps.clone();
            let idx = idx.clone();
            let cancel = cancel.clone();
            let counter = down_bytes.clone();
            let errs = errors.clone();
            workers.spawn(async move {
                let mut consecutive_fail = 0u32;
                while !cancel.load(Ordering::Relaxed)
                    && deadline.is_none_or(|dl| Instant::now() < dl)
                {
                    let ep = &eps[idx.fetch_add(1, Ordering::Relaxed) % eps.len()];
                    let req = match build_request(&client, ep, false) {
                        Ok(r) => r,
                        Err(e) => {
                            record_err(&errs, e).await;
                            break;
                        }
                    };
                    let send_fut = req.send();
                    let resp = match deadline {
                        Some(dl) => {
                            let Some(rem) = dl.checked_duration_since(Instant::now()) else {
                                break;
                            };
                            match tokio::time::timeout(rem, send_fut).await {
                                Ok(r) => r,
                                Err(_) => break,
                            }
                        }
                        None => send_fut.await,
                    };
                    match resp {
                        Ok(mut r) if r.status().is_success() => {
                            consecutive_fail = 0;
                            while !cancel.load(Ordering::Relaxed) {
                                let chunk_fut = r.chunk();
                                let chunk_res = match deadline {
                                    Some(dl) => {
                                        let Some(rem) = dl.checked_duration_since(Instant::now())
                                        else {
                                            break;
                                        };
                                        match tokio::time::timeout(rem, chunk_fut).await {
                                            Ok(res) => res,
                                            Err(_) => break,
                                        }
                                    }
                                    None => chunk_fut.await,
                                };
                                match chunk_res {
                                    Ok(Some(bytes)) => {
                                        counter.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                                    }
                                    Ok(None) => break,
                                    Err(_) => break,
                                }
                            }
                        }
                        Ok(r) => {
                            consecutive_fail += 1;
                            record_err(&errs, format!("下载节点返回 HTTP {}", r.status().as_u16()))
                                .await;
                            if consecutive_fail >= (eps.len() as u32 * 2).max(4) {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(300)).await;
                        }
                        Err(e) => {
                            consecutive_fail += 1;
                            record_err(&errs, format!("下载请求失败: {e}")).await;
                            if consecutive_fail >= (eps.len() as u32 * 2).max(4) {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(300)).await;
                        }
                    }
                }
            });
        }
    }

    if mode != FullSpeedMode::Download {
        let eps = Arc::new(profile.upload_endpoints.clone());
        let idx = Arc::new(AtomicUsize::new(0));
        let count = eps.len().clamp(1, MAX_WORKERS_PER_DIR);
        let payload = axum::body::Bytes::from(vec![0x55u8; UPLOAD_BODY_BYTES]);
        for _ in 0..count {
            let client = client.clone();
            let eps = eps.clone();
            let idx = idx.clone();
            let cancel = cancel.clone();
            let counter = up_bytes.clone();
            let errs = errors.clone();
            let body_bytes = payload.clone();
            workers.spawn(async move {
                let mut consecutive_fail = 0u32;
                while !cancel.load(Ordering::Relaxed)
                    && deadline.is_none_or(|dl| Instant::now() < dl)
                {
                    let ep = &eps[idx.fetch_add(1, Ordering::Relaxed) % eps.len()];
                    let req = match build_request(&client, ep, true) {
                        Ok(r) => r,
                        Err(e) => {
                            record_err(&errs, e).await;
                            break;
                        }
                    };
                    let len = body_bytes.len() as u64;
                    let send_fut = req
                        .header("Content-Type", "application/octet-stream")
                        .body(body_bytes.clone())
                        .send();
                    let resp = match deadline {
                        Some(dl) => {
                            let Some(rem) = dl.checked_duration_since(Instant::now()) else {
                                break;
                            };
                            match tokio::time::timeout(rem, send_fut).await {
                                Ok(r) => r,
                                Err(_) => break,
                            }
                        }
                        None => send_fut.await,
                    };
                    match resp {
                        Ok(r) if r.status().is_success() => {
                            consecutive_fail = 0;
                            counter.fetch_add(len, Ordering::Relaxed);
                        }
                        Ok(r) => {
                            consecutive_fail += 1;
                            record_err(&errs, format!("上传节点返回 HTTP {}", r.status().as_u16()))
                                .await;
                            if consecutive_fail >= (eps.len() as u32 * 2).max(4) {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(300)).await;
                        }
                        Err(e) => {
                            consecutive_fail += 1;
                            record_err(&errs, format!("上传请求失败: {e}")).await;
                            if consecutive_fail >= (eps.len() as u32 * 2).max(4) {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(300)).await;
                        }
                    }
                }
            });
        }
    }

    while workers.join_next().await.is_some() {}
    cancel.store(true, Ordering::Relaxed);
    sampler.abort();
    let _ = sampler.await;

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let elapsed_s = (elapsed_ms as f64 / 1000.0).max(0.05);
    let final_down = down_bytes.load(Ordering::Relaxed);
    let final_up = up_bytes.load(Ordering::Relaxed);
    let mut err_list = errors.lock().await.clone();
    if mode != FullSpeedMode::Upload && final_down == 0 && err_list.is_empty() {
        err_list.push("所有下载测速点均不可用".into());
    }
    if mode != FullSpeedMode::Download && final_up == 0 && err_list.is_empty() {
        err_list.push("所有上传测速点均不可用".into());
    }

    let mut g = shared.lock().await;
    if g.generation == run_gen {
        g.status.running = false;
        g.status.elapsed_ms = elapsed_ms;
        g.status.download_bytes = final_down;
        g.status.upload_bytes = final_up;
        g.status.avg_download_bps = final_down as f64 / elapsed_s;
        g.status.avg_upload_bps = final_up as f64 / elapsed_s;
        g.status.errors = err_list;
        g.status.state = if g.status.errors.is_empty() {
            "completed"
        } else {
            "error"
        };
        g.cancel = None;
        g.task = None;
    }
}

async fn record_err(errs: &Mutex<Vec<String>>, msg: String) {
    let mut g = errs.lock().await;
    if g.len() < 3 && !g.iter().any(|x| x == &msg) {
        g.push(msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalizes_paomanlema_v2_config() {
        let raw = r#"{
            "format": "SPEED_TEST_CONFIG",
            "version": 2,
            "selectedProfileId": 2,
            "profiles": [
                {
                    "id": 1,
                    "name": "电信节点",
                    "downloadUrls": ["https://example.com/down.bin", "http://127.0.0.1/bad"],
                    "uploadUrls": ["https://example.com/up"]
                },
                {
                    "id": 2,
                    "name": "自定义头节点",
                    "downloadEndpoints": [{"url":"https://cdn.example.net/test.bin","method":"get","headers":{"Referer":"https://example.net"}}]
                }
            ]
        }"#;
        let parsed: SpeedProfilesConfig = serde_json::from_str(raw).unwrap();
        let clean = sanitize_profiles_config(parsed).unwrap();
        assert_eq!(clean.selected_profile_id, 2);
        assert_eq!(clean.profiles.len(), 2);
        assert_eq!(clean.profiles[0].download_endpoints.len(), 1);
        assert_eq!(clean.profiles[0].download_urls, vec!["https://example.com/down.bin"]);
        assert_eq!(clean.profiles[1].download_endpoints[0].method, "GET");
        assert_eq!(
            clean.profiles[1].download_endpoints[0].headers.get("Referer").map(String::as_str),
            Some("https://example.net")
        );
    }

    #[test]
    fn rejects_invalid_format_and_loopback_urls() {
        assert!(validate_speed_url("http://127.0.0.1:9460/state").is_err());
        assert!(validate_speed_url("http://localhost/test").is_err());
        assert!(validate_speed_url("http://[::1]/test").is_err());
        assert!(validate_speed_url("file:///etc/passwd").is_err());
        assert!(validate_speed_url("https://speed.cloudflare.com/__down").is_ok());

        let bad = SpeedProfilesConfig {
            format: "NOT_VALID".into(),
            ..Default::default()
        };
        assert!(sanitize_profiles_config(bad).is_err());
    }
}
