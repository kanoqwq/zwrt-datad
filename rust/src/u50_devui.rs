//! Managed optional U50 Pro screen UI (`zwrt-devui-u50pro`) supervision & wallpaper control.
//!
//! All DevUI files live under `/cache/zwrt-devui-u50pro-app` (or `ZWRT_DATAD_DEVUI_DIR`
//! in host tests). Failures here are strictly isolated from `zwrt-datad` telemetry,
//! WebUI, and cellular controls.
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, UNIX_EPOCH},
};

const DEFAULT_DIR: &str = "/cache/zwrt-devui-u50pro-app";
const BIN_NAME: &str = "zwrt-devui-u50pro";
const START_SCRIPT: &str = "start_u50pro.sh";
const FONT_NAME: &str = "NotoSansSC.ttf";
const EOSD_ASSETS: &str = "eosd-assets.bin";
const AUTOSTART_FILE: &str = "autostart";
const PID_FILE: &str = "devui.pid";
const WALLPAPER_PNG: &str = "wallpaper.png";
const WALLPAPER_JPG: &str = "wallpaper.jpg";
const WALLPAPER_CFG: &str = "wallpaper.cfg";
const MAX_WALLPAPER_BYTES: usize = 2 * 1024 * 1024;
const NES_ROMS_SUBDIR: &str = "roms";
const MAX_NES_ROM_BYTES: usize = 4 * 1024 * 1024;
const MAX_NES_ROMS: usize = 128;
const MAX_NES_FILENAME_BYTES: usize = 92;
const DEFAULT_DIM: i64 = 28;
const DEFAULT_BLUR: i64 = 46;
const DEFAULT_THEME_COLOR: &str = "#38d0ff";
const DEFAULT_HOME_LAYOUT: &str = "classic";
const VALID_HOME_LAYOUTS: [&str; 6] = ["classic", "amoled", "aurora", "nord", "zen", "catppuccin"];
const VALID_HOME_TILES: [&str; 12] = [
    "month_data",
    "day_data",
    "memory",
    "temps",
    "cpu",
    "qci_ambr",
    "signal",
    "clients",
    "battery",
    "uptime",
    "cat",
    "sms",
];

pub fn dir() -> PathBuf {
    std::env::var("ZWRT_DATAD_DEVUI_DIR")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DIR))
}

fn is_regular_no_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
}

fn file_sha256(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let digest = Sha256::digest(&bytes);
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn file_mtime(path: &Path) -> Option<u64> {
    fs::symlink_metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

fn read_autostart(root: &Path) -> bool {
    let path = root.join(AUTOSTART_FILE);
    if !is_regular_no_symlink(&path) {
        return false;
    }
    fs::read_to_string(path)
        .map(|s| matches!(s.trim(), "1" | "true" | "on" | "yes"))
        .unwrap_or(false)
}

fn valid_home_layout(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    VALID_HOME_LAYOUTS
        .iter()
        .copied()
        .find(|&candidate| candidate.eq_ignore_ascii_case(trimmed))
}

fn valid_home_tile(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    VALID_HOME_TILES
        .iter()
        .copied()
        .find(|&candidate| candidate.eq_ignore_ascii_case(trimmed))
}

fn parse_home_tiles_csv(raw: &str) -> Vec<String> {
    let parsed: Vec<String> = raw
        .split(',')
        .filter_map(|part| valid_home_tile(part).map(str::to_owned))
        .take(4)
        .collect();
    if parsed.len() == 4 { parsed } else { Vec::new() }
}

fn read_wallpaper_cfg(root: &Path) -> (i64, i64, bool, String, String, String, Vec<String>) {
    let mut dim = DEFAULT_DIM;
    let mut blur = DEFAULT_BLUR;
    let mut liquid_glass = true;
    let mut theme_color = DEFAULT_THEME_COLOR.to_owned();
    let mut surface_color = "#161e2c".to_owned();
    let mut home_layout = DEFAULT_HOME_LAYOUT.to_owned();
    let mut home_tiles: Vec<String> = Vec::new();
    let path = root.join(WALLPAPER_CFG);
    if is_regular_no_symlink(&path)
        && let Ok(text) = fs::read_to_string(path)
    {
        for line in text.lines().take(24) {
            if let Some(rest) = line.trim().strip_prefix("dim=")
                && let Ok(v) = rest.trim().parse::<i64>()
            {
                dim = v.clamp(0, 85);
            } else if let Some(rest) = line.trim().strip_prefix("blur=")
                && let Ok(v) = rest.trim().parse::<i64>()
            {
                blur = v.clamp(0, 100);
            } else if let Some(rest) = line.trim().strip_prefix("liquid_glass=") {
                if matches!(rest.trim(), "0" | "1") { liquid_glass = rest.trim() == "1"; }
            } else if let Some(rest) = line.trim().strip_prefix("theme_color=")
                && let Some(color) = valid_theme_color(rest.trim()) {
                theme_color = color;
            } else if let Some(rest) = line.trim().strip_prefix("surface_color=")
                && let Some(color) = valid_theme_color(rest.trim()) {
                surface_color = color;
            } else if let Some(rest) = line.trim().strip_prefix("home_layout=")
                && let Some(layout) = valid_home_layout(rest) {
                home_layout = layout.to_owned();
            } else if let Some(rest) = line.trim().strip_prefix("home_tiles=") {
                home_tiles = parse_home_tiles_csv(rest);
            }
        }
    }
    (dim, blur, liquid_glass, theme_color, surface_color, home_layout, home_tiles)
}

fn valid_theme_color(raw: &str) -> Option<String> {
    (raw.len() == 7 && raw.starts_with('#') && raw.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit))
        .then(|| raw.to_ascii_lowercase())
}

#[cfg(unix)]
fn proc_stat_state_and_ppid(pid: i32) -> Option<(char, i32)> {
    let raw = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rparen = raw.rfind(')')?;
    let rest = raw.get(rparen + 2..)?;
    let mut parts = rest.split_whitespace();
    let state = parts.next()?.chars().next()?;
    let ppid = parts.next()?.parse::<i32>().ok()?;
    Some((state, ppid))
}

#[cfg(unix)]
fn pid_matches_devui(pid: i32, root: &Path) -> bool {
    if pid <= 1 {
        return false;
    }
    // Never treat zombie/dead processes as running (reaped or about to be reaped).
    if let Some((state, _)) = proc_stat_state_and_ppid(pid)
        && matches!(state, 'Z' | 'X' | 'x')
    {
        return false;
    }
    // A shell launching start_u50pro.sh also contains BIN_NAME in its argv.
    // Match the executable itself, including a running previous file after an
    // atomic replacement, so wrappers cannot be reported or signalled as UI.
    fs::read_link(format!("/proc/{pid}/exe"))
        .map(|exe| devui_executable_matches(&exe, root))
        .unwrap_or(false)
}

#[cfg(unix)]
fn devui_executable_matches(exe: &Path, root: &Path) -> bool {
    let text = exe.as_os_str().to_string_lossy();
    Path::new(text.strip_suffix(" (deleted)").unwrap_or(&text)) == root.join(BIN_NAME)
}

/// Returns `(main_pids, guard_pids)` for all live `zwrt-devui-u50pro` processes.
/// `rt_guard` is forked directly by the main UI process (so its `ppid` is another
/// live DevUI PID) and intentionally ignores `SIGTERM` so it can restore the OEM
/// screen if the parent dies.
#[cfg(unix)]
fn find_split_pids(root: &Path) -> (Vec<i32>, Vec<i32>) {
    let mut found: Vec<(i32, i32)> = Vec::new();
    let pid_file_pid = {
        let pid_file = root.join(PID_FILE);
        if is_regular_no_symlink(&pid_file) {
            fs::read_to_string(&pid_file)
                .ok()
                .and_then(|t| t.trim().parse::<i32>().ok())
                .filter(|&p| pid_matches_devui(p, root))
        } else {
            None
        }
    };
    if let Some(pid) = pid_file_pid
        && let Some((_, ppid)) = proc_stat_state_and_ppid(pid)
    {
        found.push((pid, ppid));
    }
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !name.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            if let Ok(pid) = name.parse::<i32>()
                && !found.iter().any(|&(p, _)| p == pid)
                && pid_matches_devui(pid, root)
                && let Some((_, ppid)) = proc_stat_state_and_ppid(pid)
            {
                found.push((pid, ppid));
            }
        }
    }
    let all_pids: Vec<i32> = found.iter().map(|&(p, _)| p).collect();
    let mut mains = Vec::new();
    let mut guards = Vec::new();
    for &(pid, ppid) in &found {
        if all_pids.contains(&ppid) {
            guards.push(pid);
        } else {
            mains.push(pid);
        }
    }
    (mains, guards)
}

#[cfg(unix)]
fn find_pids(root: &Path) -> Vec<i32> {
    let (mut mains, guards) = find_split_pids(root);
    mains.extend(guards);
    mains
}

#[cfg(not(unix))]
fn find_pids(_root: &Path) -> Vec<i32> {
    Vec::new()
}

/// True while at least one live `zwrt-devui-u50pro` process is running (meaning
/// the official `zte_topsw_qtui` process is SIGSTOP'd and cannot clear `lcd_loginfo`).
pub fn is_running() -> bool {
    !find_pids(&dir()).is_empty()
}

/// Clear the volatile RAM-only `lcd_loginfo` flag via `cfg set lcd_loginfo=`.
/// Never calls `cfg save` and never touches flash or user settings.
pub fn clear_oem_lcd_loginfo() -> bool {
    let bin = std::env::var("ZWRT_DATAD_U50_CFG_BIN").unwrap_or_else(|_| "/usr/bin/cfg".into());
    if !Path::new(&bin).is_file() {
        return false;
    }
    Command::new(&bin)
        .args(["set", "lcd_loginfo="])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(unix)]
fn send_signal(pid: i32, sig: libc::c_int) -> bool {
    if pid <= 1 {
        return false;
    }
    unsafe { libc::kill(pid as libc::pid_t, sig) == 0 }
}

#[cfg(not(unix))]
fn send_signal(_pid: i32, _sig: i32) -> bool {
    false
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("invalid path")?;
    let tmp = parent.join(format!(
        ".{}.tmp.{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
        std::process::id()
    ));
    let mut file = fs::File::create(&tmp).map_err(|e| format!("create temp file: {e}"))?;
    file.write_all(data)
        .map_err(|e| format!("write temp file: {e}"))?;
    let _ = file.sync_all();
    drop(file);
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("replace {}: {e}", path.display())
    })
}

fn current_wallpaper(root: &Path) -> Option<(&'static str, PathBuf)> {
    let png = root.join(WALLPAPER_PNG);
    if is_regular_no_symlink(&png) {
        return Some(("png", png));
    }
    let jpg = root.join(WALLPAPER_JPG);
    if is_regular_no_symlink(&jpg) {
        return Some(("jpg", jpg));
    }
    None
}

pub fn unsupported_status() -> Value {
    json!({
        "supported": false,
        "ignored": true,
        "installed": false,
        "running": false,
        "pid": Value::Null,
        "pids": [],
        "autostart": false,
    })
}

pub fn status() -> Value {
    let root = dir();
    let bin = root.join(BIN_NAME);
    let script = root.join(START_SCRIPT);
    let installed = is_regular_no_symlink(&bin) && is_regular_no_symlink(&script);
    let pids = if installed {
        find_pids(&root)
    } else {
        Vec::new()
    };
    let running = !pids.is_empty();
    let autostart = read_autostart(&root);
    let (dim, blur, liquid_glass, theme_color, surface_color, home_layout, home_tiles) = read_wallpaper_cfg(&root);
    let wp = current_wallpaper(&root);
    let (wp_custom, wp_format, wp_bytes, wp_updated_at) = match wp {
        Some((fmt, path)) => (
            true,
            Some(fmt),
            fs::symlink_metadata(&path).map(|m| m.len()).unwrap_or(0),
            file_mtime(&path),
        ),
        None => (false, None, 0, None),
    };
    json!({
        "supported": true,
        "dir": root.display().to_string(),
        "installed": installed,
        "running": running,
        "pid": pids.first().copied(),
        "pids": pids,
        "autostart": autostart,
        "binary_bytes": if installed { fs::symlink_metadata(&bin).map(|m| m.len()).unwrap_or(0) } else { 0 },
        "binary_sha256": if installed { file_sha256(&bin) } else { None },
        "assets": {
            "font": is_regular_no_symlink(&root.join(FONT_NAME)),
            "eosd": is_regular_no_symlink(&root.join(EOSD_ASSETS)),
        },
        "wallpaper": {
            "custom": wp_custom,
            "format": wp_format,
            "bytes": wp_bytes,
            "updated_at": wp_updated_at,
            "dim": dim,
            "blur": blur,
            "liquid_glass": liquid_glass,
            "theme_color": theme_color,
            "surface_color": surface_color,
            "home_layout": home_layout,
            "home_tiles": home_tiles,
        }
    })
}

pub fn start() -> Result<Value, String> {
    let root = dir();
    let bin = root.join(BIN_NAME);
    let script = root.join(START_SCRIPT);
    if !is_regular_no_symlink(&bin) || !is_regular_no_symlink(&script) {
        return Err(format!("DevUI is not installed in {}", root.display()));
    }
    if !find_pids(&root).is_empty() {
        return Ok(status());
    }
    let log = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(root.join("devui.log"))
        .map_err(|e| format!("open devui.log: {e}"))?;
    let mut cmd = Command::new("/bin/sh");
    cmd.arg(&script)
        .arg("--seconds")
        .arg("0")
        .arg("--allow-controls")
        .current_dir(&root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                // Ensure DevUI never inherits blocked or ignored signals from datad/tokio.
                let mut empty: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut empty);
                libc::sigprocmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut());
                libc::signal(libc::SIGTERM, libc::SIG_DFL);
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                libc::signal(libc::SIGHUP, libc::SIG_DFL);
                libc::signal(libc::SIGUSR1, libc::SIG_DFL);
                Ok(())
            });
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch DevUI: {e}"))?;
    // Detached daemon: wait briefly to catch immediate launch errors, then hand
    // the Child to a background reaper thread so exiting DevUI never turns into
    // an un-reaped zombie child of zwrt-datad.
    for _ in 0..20 {
        if let Ok(Some(exit)) = child.try_wait() {
            let reason = fs::read_to_string(root.join("devui.log")).unwrap_or_default();
            let detail = reason.trim();
            return Err(if detail.is_empty() {
                format!("DevUI exited immediately ({exit})")
            } else {
                format!("DevUI failed to start: {detail}")
            });
        }
        // Observe the full startup window; exec alone does not mean that the
        // directory, font and display checks have succeeded.
        std::thread::sleep(Duration::from_millis(125));
    }
    let _ = std::thread::Builder::new()
        .name("devui-reaper".into())
        .spawn(move || {
            let _ = child.wait();
        });
    let st = status();
    if st.get("running").and_then(Value::as_bool) != Some(true) {
        let reason = fs::read_to_string(root.join("devui.log")).unwrap_or_default();
        let detail = reason.trim();
        return Err(if detail.is_empty() {
            "DevUI process did not become active".into()
        } else {
            format!("DevUI did not start: {detail}")
        });
    }
    let _ = clear_oem_lcd_loginfo();
    Ok(st)
}

pub fn stop() -> Result<Value, String> {
    let root = dir();
    if find_pids(&root).is_empty() {
        let _ = fs::remove_file(root.join(PID_FILE));
        return Ok(status());
    }
    #[cfg(unix)]
    {
        // Step 1: Signal only main UI PID(s) with SIGTERM so their rt_guard child
        // stays alive and cleanly restores OEM UI, touch grab, and backlight.
        let (mains, _) = find_split_pids(&root);
        for &pid in &mains {
            let _ = send_signal(pid, libc::SIGTERM);
        }
        for tick in 0..32 {
            if find_pids(&root).is_empty() {
                break;
            }
            if tick == 16 {
                // Re-send SIGTERM to any still-running main PID in case an earlier
                // signal landed while the UI was waking/switching state.
                let (cur_mains, _) = find_split_pids(&root);
                for &pid in &cur_mains {
                    let _ = send_signal(pid, libc::SIGTERM);
                }
            }
            std::thread::sleep(Duration::from_millis(125));
        }
        // Step 2: If a main UI process is still wedged (e.g. blocked HTTP join),
        // SIGKILL ONLY the main PID — never rt_guard. u50pro_runtime's guard
        // specifically detects writer death via pipe EOF and restores the OEM display.
        let (still_mains, _) = find_split_pids(&root);
        if !still_mains.is_empty() {
            for &pid in &still_mains {
                let _ = send_signal(pid, libc::SIGKILL);
            }
            for _ in 0..32 {
                if find_pids(&root).is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(125));
            }
        }
    }
    let st = status();
    if st.get("running").and_then(Value::as_bool) == Some(true) {
        return Err("DevUI is still running after SIGTERM".into());
    }
    let _ = fs::remove_file(root.join(PID_FILE));
    Ok(st)
}

pub fn restart() -> Result<Value, String> {
    let _ = stop()?;
    // Give OEM qtui & framebuffer/backlight a brief moment to settle before re-acquiring.
    std::thread::sleep(Duration::from_millis(300));
    match start() {
        Ok(v) => Ok(v),
        Err(_) => {
            std::thread::sleep(Duration::from_millis(500));
            start()
        }
    }
}

pub fn set_autostart(enabled: bool) -> Result<Value, String> {
    let root = dir();
    if !root.is_dir() {
        return Err(format!(
            "DevUI directory does not exist: {}",
            root.display()
        ));
    }
    write_atomic(
        &root.join(AUTOSTART_FILE),
        if enabled { b"1\n" } else { b"0\n" },
    )?;
    Ok(status())
}

/// Authenticated, on-demand preview only: keep image bytes out of status polling.
pub fn wallpaper_get() -> Result<Value, String> {
    wallpaper_get_in(&dir())
}

fn wallpaper_get_in(root: &Path) -> Result<Value, String> {
    let Some((fmt, path)) = current_wallpaper(root) else {
        return Ok(json!({"custom": false}));
    };
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|e| format!("read wallpaper: {e}"))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("wallpaper metadata: {e}"))?;
    if !meta.is_file() || !(16..=MAX_WALLPAPER_BYTES as u64).contains(&meta.len()) {
        return Err("wallpaper is not a regular image within the size limit".into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_WALLPAPER_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read wallpaper: {e}"))?;
    let valid_header = if fmt == "png" {
        bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    } else {
        bytes.starts_with(&[0xFF, 0xD8, 0xFF])
    };
    if bytes.len() < 16 || bytes.len() > MAX_WALLPAPER_BYTES || !valid_header {
        return Err("wallpaper has an invalid image header or size".into());
    }
    Ok(json!({
        "custom": true,
        "mime": if fmt == "png" { "image/png" } else { "image/jpeg" },
        "image_base64": BASE64.encode(&bytes),
    }))
}

pub fn wallpaper_set(params: &Value) -> Result<Value, String> {
    let root = dir();
    if !root.is_dir() {
        return Err(format!(
            "DevUI directory does not exist: {}",
            root.display()
        ));
    }
    let clear = params
        .get("clear")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (mut dim, mut blur, mut liquid_glass, mut theme_color, mut surface_color, mut home_layout, mut home_tiles) = read_wallpaper_cfg(&root);
    if let Some(value) = params.get("liquid_glass") {
        liquid_glass = value.as_bool().ok_or("liquid_glass must be boolean")?;
    }
    if let Some(value) = params.get("theme_color") {
        theme_color = value.as_str().and_then(valid_theme_color).ok_or("theme_color must be #RRGGBB")?;
    }
    if let Some(value) = params.get("surface_color") {
        surface_color = value.as_str().and_then(valid_theme_color).ok_or("surface_color must be #RRGGBB")?;
    }
    if let Some(value) = params.get("home_layout") {
        home_layout = value
            .as_str()
            .and_then(valid_home_layout)
            .ok_or("home_layout must be one of classic/amoled/aurora/nord/zen/catppuccin")?
            .to_owned();
    }
    if let Some(value) = params.get("home_tiles") {
        let arr = value
            .as_array()
            .ok_or("home_tiles must be an array of 0 or 4 tile IDs")?;
        if arr.is_empty() {
            home_tiles.clear();
        } else if arr.len() == 4 {
            let mut next = Vec::with_capacity(4);
            for item in arr {
                let id = item
                    .as_str()
                    .and_then(valid_home_tile)
                    .ok_or("invalid home_tiles item")?;
                next.push(id.to_owned());
            }
            home_tiles = next;
        } else {
            return Err("home_tiles must contain 0 or 4 tile IDs".into());
        }
    }
    if let Some(d) = params.get("dim").and_then(Value::as_i64) {
        if !(0..=85).contains(&d) {
            return Err("dim must be 0..85".into());
        }
        dim = d;
    }
    if let Some(b) = params.get("blur").and_then(Value::as_i64) {
        if !(0..=100).contains(&b) {
            return Err("blur must be 0..100".into());
        }
        blur = b;
    }

    if clear {
        let _ = fs::remove_file(root.join(WALLPAPER_PNG));
        let _ = fs::remove_file(root.join(WALLPAPER_JPG));
        let _ = fs::remove_file(root.join(WALLPAPER_CFG));
    } else {
        if let Some(b64) = params.get("image_base64").and_then(Value::as_str) {
            let trimmed = b64.trim();
            let raw_b64 = trimmed
                .split_once(",")
                .filter(|(head, _)| head.starts_with("data:image/"))
                .map(|(_, data)| data)
                .unwrap_or(trimmed);
            let bytes = BASE64
                .decode(raw_b64.as_bytes())
                .map_err(|_| "invalid base64 image payload".to_owned())?;
            if bytes.len() < 16 || bytes.len() > MAX_WALLPAPER_BYTES {
                return Err(format!(
                    "wallpaper image size must be 16..{} bytes",
                    MAX_WALLPAPER_BYTES
                ));
            }
            let is_png = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
            let is_jpg = bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
            if !is_png && !is_jpg {
                return Err("wallpaper must be a valid PNG or JPEG image".into());
            }
            let (keep_name, drop_name) = if is_png {
                (WALLPAPER_PNG, WALLPAPER_JPG)
            } else {
                (WALLPAPER_JPG, WALLPAPER_PNG)
            };
            let existing = fs::metadata(root.join(WALLPAPER_PNG))
                .map(|m| m.len())
                .unwrap_or(0)
                + fs::metadata(root.join(WALLPAPER_JPG))
                    .map(|m| m.len())
                    .unwrap_or(0);
            crate::u50_sys::check_storage_headroom(&root, bytes.len() as u64, existing)?;
            write_atomic(&root.join(keep_name), &bytes)?;
            let _ = fs::remove_file(root.join(drop_name));
        } else if current_wallpaper(&root).is_none()
            && !["dim", "blur", "liquid_glass", "theme_color", "surface_color", "home_layout", "home_tiles"].iter().any(|k| params.get(k).is_some()) {
            return Err("image_base64 or clear=true is required".into());
        }
        let mut cfg = format!(
            "dim={dim}\nblur={blur}\nliquid_glass={}\ntheme_color={theme_color}\nsurface_color={surface_color}\nhome_layout={home_layout}\n",
            u8::from(liquid_glass)
        );
        if home_tiles.len() == 4 {
            cfg.push_str(&format!("home_tiles={}\n", home_tiles.join(",")));
        }
        write_atomic(&root.join(WALLPAPER_CFG), cfg.as_bytes())?;
    }

    notify_reload_in(&root);
    Ok(status())
}

pub fn notify_reload() {
    notify_reload_in(&dir());
}

fn notify_reload_in(root: &Path) {
    #[cfg(unix)]
    {
        let pids = find_pids(root);
        if let Some(&main_pid) = pids.first() {
            let _ = send_signal(main_pid, libc::SIGUSR1);
        }
    }
    #[cfg(not(unix))]
    let _ = root;
}

fn sanitize_nes_filename(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("filename is required".into());
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.contains("..")
        || trimmed.starts_with('.')
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err("invalid ROM filename".into());
    }
    let normalized = if trimmed.len() >= 4 && trimmed[trimmed.len() - 4..].eq_ignore_ascii_case(".nes") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.nes")
    };
    let stem = &normalized[..normalized.len() - 4];
    if stem.trim().is_empty() || normalized.len() > MAX_NES_FILENAME_BYTES {
        return Err("ROM filename must be 1..88 bytes plus .nes".into());
    }
    Ok(normalized)
}

fn parse_ines_header(header: &[u8]) -> Option<(u16, u32, u32)> {
    if header.len() < 16 || &header[0..4] != b"NES\x1a" {
        return None;
    }
    let is_nes2 = (header[7] & 0x0C) == 0x08;
    let (mapper, prg_units, chr_units) = if is_nes2 {
        let m = ((header[6] as u16) >> 4)
            | ((header[7] as u16) & 0xF0)
            | (((header[8] as u16) & 0x0F) << 8);
        let p = (header[4] as u32) | (((header[9] as u32) & 0x0F) << 8);
        let c = (header[5] as u32) | (((header[9] as u32) & 0xF0) << 4);
        (m, p, c)
    } else {
        let dirty = (header[12] | header[13] | header[14] | header[15]) != 0;
        let m = if dirty {
            (header[6] as u16) >> 4
        } else {
            ((header[6] as u16) >> 4) | ((header[7] as u16) & 0xF0)
        };
        (m, header[4] as u32, header[5] as u32)
    };
    Some((mapper, prg_units * 16, chr_units * 8))
}

fn nes_companion_files(roms_dir: &Path, stem: &str) -> [PathBuf; 4] {
    [
        roms_dir.join(format!("{stem}.s1.nessave")),
        roms_dir.join(format!("{stem}.s2.nessave")),
        roms_dir.join(format!("{stem}.s3.nessave")),
        roms_dir.join(format!("{stem}.sav")),
    ]
}

fn nes_list_in(root: &Path) -> Value {
    let roms_dir = root.join(NES_ROMS_SUBDIR);
    let mut rows: Vec<(String, Value, u64)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&roms_dir) {
        for entry in entries.flatten() {
            let fname = match entry.file_name().into_string() {
                Ok(s) => s,
                Err(_) => continue,
            };
            if fname.starts_with('.')
                || fname.len() < 5
                || !fname[fname.len() - 4..].eq_ignore_ascii_case(".nes")
            {
                continue;
            }
            let path = entry.path();
            if !is_regular_no_symlink(&path) {
                continue;
            }
            let meta = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let bytes = meta.len();
            if bytes < 16 {
                continue;
            }
            let stem = &fname[..fname.len() - 4];
            let mut hdr = [0u8; 16];
            let parsed = fs::File::open(&path)
                .ok()
                .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut hdr).ok())
                .and_then(|_| parse_ines_header(&hdr));
            let companions = nes_companion_files(&roms_dir, stem);
            let mut save_slots: Vec<u8> = Vec::new();
            for (idx, p) in companions[..3].iter().enumerate() {
                if is_regular_no_symlink(p) {
                    save_slots.push((idx + 1) as u8);
                }
            }
            let has_sram = is_regular_no_symlink(&companions[3]);
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            rows.push((
                fname.clone(),
                json!({
                    "file": fname,
                    "name": stem,
                    "bytes": bytes,
                    "mapper": parsed.map(|v| v.0),
                    "prg_kb": parsed.map(|v| v.1),
                    "chr_kb": parsed.map(|v| v.2),
                    "save_slots": save_slots,
                    "has_sram": has_sram,
                    "modified_at": modified,
                }),
                bytes,
            ));
        }
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.truncate(MAX_NES_ROMS);
    let total_bytes: u64 = rows.iter().map(|r| r.2).sum();
    let roms: Vec<Value> = rows.into_iter().map(|r| r.1).collect();
    json!({
        "dir": roms_dir.display().to_string(),
        "count": roms.len(),
        "total_bytes": total_bytes,
        "max_rom_bytes": MAX_NES_ROM_BYTES,
        "roms": roms,
    })
}

pub fn nes_list() -> Value {
    nes_list_in(&dir())
}

fn nes_upload_in(root: &Path, params: &Value) -> Result<Value, String> {
    if !root.is_dir() {
        return Err(format!(
            "DevUI directory does not exist: {}",
            root.display()
        ));
    }
    let raw_name = params
        .get("filename")
        .and_then(Value::as_str)
        .ok_or_else(|| "filename is required".to_owned())?;
    let filename = sanitize_nes_filename(raw_name)?;
    let b64 = params
        .get("data_base64")
        .and_then(Value::as_str)
        .ok_or_else(|| "data_base64 is required".to_owned())?;
    let trimmed = b64.trim();
    let raw_b64 = trimmed
        .split_once(",")
        .filter(|(head, _)| head.starts_with("data:"))
        .map(|(_, data)| data)
        .unwrap_or(trimmed);
    let bytes = BASE64
        .decode(raw_b64.as_bytes())
        .map_err(|_| "invalid base64 ROM payload".to_owned())?;
    if bytes.len() < 16 || bytes.len() > MAX_NES_ROM_BYTES {
        return Err(format!(
            "ROM size must be 16..{} bytes",
            MAX_NES_ROM_BYTES
        ));
    }
    if parse_ines_header(&bytes[..16]).is_none() {
        return Err("file is not a valid iNES (.nes) ROM (missing NES\\x1A header)".into());
    }
    let roms_dir = root.join(NES_ROMS_SUBDIR);
    fs::create_dir_all(&roms_dir).map_err(|e| format!("create roms dir failed: {e}"))?;
    let target = roms_dir.join(&filename);
    let overwrite = params
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !overwrite && fs::symlink_metadata(&target).is_ok() {
        return Err(format!("ROM already exists: {filename}"));
    }
    if fs::symlink_metadata(&target)
        .map(|m| !m.file_type().is_file())
        .unwrap_or(false)
    {
        return Err("refusing to overwrite non-regular file".into());
    }
    let existing = fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    crate::u50_sys::check_storage_headroom(&roms_dir, bytes.len() as u64, existing)?;
    write_atomic(&target, &bytes)?;
    Ok(nes_list_in(root))
}

pub fn nes_upload(params: &Value) -> Result<Value, String> {
    nes_upload_in(&dir(), params)
}

fn nes_delete_in(root: &Path, params: &Value) -> Result<Value, String> {
    let raw_name = params
        .get("filename")
        .and_then(Value::as_str)
        .ok_or_else(|| "filename is required".to_owned())?;
    let filename = sanitize_nes_filename(raw_name)?;
    let delete_saves = params
        .get("delete_saves")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let roms_dir = root.join(NES_ROMS_SUBDIR);
    let target = roms_dir.join(&filename);
    if !is_regular_no_symlink(&target) {
        return Err(format!("ROM not found: {filename}"));
    }
    fs::remove_file(&target).map_err(|e| format!("delete ROM failed: {e}"))?;
    if delete_saves {
        let stem = &filename[..filename.len() - 4];
        for p in nes_companion_files(&roms_dir, stem) {
            if is_regular_no_symlink(&p) {
                let _ = fs::remove_file(p);
            }
        }
    }
    Ok(nes_list_in(root))
}

pub fn nes_delete(params: &Value) -> Result<Value, String> {
    nes_delete_in(&dir(), params)
}

fn nes_rename_in(root: &Path, params: &Value) -> Result<Value, String> {
    let from = sanitize_nes_filename(
        params
            .get("from")
            .and_then(Value::as_str)
            .ok_or_else(|| "from filename is required".to_owned())?,
    )?;
    let to = sanitize_nes_filename(
        params
            .get("to")
            .and_then(Value::as_str)
            .ok_or_else(|| "to filename is required".to_owned())?,
    )?;
    if from == to {
        return Ok(nes_list_in(root));
    }
    let roms_dir = root.join(NES_ROMS_SUBDIR);
    let src = roms_dir.join(&from);
    let dst = roms_dir.join(&to);
    if !is_regular_no_symlink(&src) {
        return Err(format!("ROM not found: {from}"));
    }
    if fs::symlink_metadata(&dst).is_ok() {
        return Err(format!("target ROM already exists: {to}"));
    }
    fs::rename(&src, &dst).map_err(|e| format!("rename ROM failed: {e}"))?;
    let from_stem = &from[..from.len() - 4];
    let to_stem = &to[..to.len() - 4];
    let src_comp = nes_companion_files(&roms_dir, from_stem);
    let dst_comp = nes_companion_files(&roms_dir, to_stem);
    for (s, d) in src_comp.iter().zip(dst_comp.iter()) {
        if is_regular_no_symlink(s) && fs::symlink_metadata(d).is_err() {
            let _ = fs::rename(s, d);
        }
    }
    Ok(nes_list_in(root))
}

pub fn nes_rename(params: &Value) -> Result<Value, String> {
    nes_rename_in(&dir(), params)
}

/// Called once at `zwrt-datad` startup (U50 Pro only): if DevUI is installed,
/// `autostart=1`, not disabled, and not already running, spawn it asynchronously
/// after a brief boot settle so it never blocks `zwrt-datad` startup.
pub fn spawn_autostart_if_enabled(disabled: bool) {
    if disabled
        || std::env::var("ZWRT_DATAD_DISABLE_DEVUI")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes"))
    {
        return;
    }
    let root = dir();
    if !is_regular_no_symlink(&root.join(BIN_NAME))
        || !is_regular_no_symlink(&root.join(START_SCRIPT))
        || !read_autostart(&root)
    {
        return;
    }
    tokio::spawn(async move {
        // Wait briefly for local datad HTTP & OEM qtui to settle after boot.
        for attempt in 0..10 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(3)).await;
            } else {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            let cur = dir();
            if !read_autostart(&cur) || !find_pids(&cur).is_empty() {
                return;
            }
            if tokio::task::spawn_blocking(start)
                .await
                .ok()
                .and_then(Result::ok)
                .is_some()
            {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_preview_rejects_invalid_and_oversized_files() {
        let tmp = std::env::temp_dir().join(format!("u50-devui-preview-{}", std::process::id()));
        fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join(WALLPAPER_PNG);
        fs::write(&path, b"not an image header at all").unwrap();
        assert!(wallpaper_get_in(&tmp).is_err());
        fs::OpenOptions::new().write(true).open(&path).unwrap()
            .set_len(MAX_WALLPAPER_BYTES as u64 + 1).unwrap();
        assert!(wallpaper_get_in(&tmp).is_err());
        fs::remove_file(&path).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/passwd", &path).unwrap();
            assert_eq!(wallpaper_get_in(&tmp).unwrap()["custom"], false);
            fs::remove_file(&path).unwrap();
        }
        fs::remove_dir(&tmp).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn executable_identity_excludes_launchers_and_other_installations() {
        let root = Path::new(DEFAULT_DIR);
        assert!(devui_executable_matches(&root.join(BIN_NAME), root));
        assert!(devui_executable_matches(
            &root.join(format!("{BIN_NAME} (deleted)")),
            root
        ));
        for exe in [
            "/bin/sh",
            "/usr/bin/zwrt-devui-u50pro",
            "/cache/zwrt-devui-u50pro-app/start_u50pro.sh",
        ] {
            assert!(!devui_executable_matches(Path::new(exe), root));
        }
    }

    #[test]
    fn wallpaper_and_autostart_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("u50-devui-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        unsafe { std::env::set_var("ZWRT_DATAD_DEVUI_DIR", &tmp) };

        let s0 = status();
        assert_eq!(s0["installed"], false);
        assert_eq!(s0["autostart"], false);
        assert_eq!(s0["wallpaper"]["custom"], false);
        assert_eq!(wallpaper_get_in(&tmp).unwrap()["custom"], false);
        assert_eq!(s0["wallpaper"]["liquid_glass"], true);
        assert_eq!(s0["wallpaper"]["theme_color"], DEFAULT_THEME_COLOR);
        let styled = wallpaper_set(&json!({"liquid_glass":false,"theme_color":"#9F7AEA","surface_color":"#243B53"})).unwrap();
        assert_eq!(styled["wallpaper"]["custom"], false);
        assert_eq!(styled["wallpaper"]["theme_color"], "#9f7aea");
        assert_eq!(styled["wallpaper"]["surface_color"], "#243b53");
        assert_eq!(
            read_wallpaper_cfg(&tmp),
            (
                DEFAULT_DIM,
                DEFAULT_BLUR,
                false,
                "#9f7aea".into(),
                "#243b53".into(),
                DEFAULT_HOME_LAYOUT.into(),
                Vec::new()
            )
        );
        for invalid in [json!({"theme_color":"red"}),json!({"theme_color":"#xyz123"}),json!({"liquid_glass":1}),json!({"surface_color":"bad"})] {
            assert!(wallpaper_set(&invalid).is_err());
        }

        let s1 = set_autostart(true).unwrap();
        assert_eq!(s1["autostart"], true);

        // Reject invalid header
        assert!(
            wallpaper_set(&json!({"image_base64": BASE64.encode(b"not-a-png-file-at-all")}))
                .is_err()
        );

        // Accept valid PNG header + custom dim/blur
        let mut fake_png = b"\x89PNG\r\n\x1a\n".to_vec();
        fake_png.extend_from_slice(&[0u8; 32]);
        let s2 = wallpaper_set(&json!({
            "image_base64": BASE64.encode(&fake_png),
            "dim": 40,
            "blur": 60
        }))
        .unwrap();
        assert_eq!(s2["wallpaper"]["custom"], true);
        assert_eq!(s2["wallpaper"]["format"], "png");
        assert_eq!(s2["wallpaper"]["dim"], 40);
        assert_eq!(s2["wallpaper"]["blur"], 60);
        assert_eq!(s2["wallpaper"]["liquid_glass"], false);
        assert_eq!(s2["wallpaper"]["theme_color"], "#9f7aea");
        assert_eq!(s2["wallpaper"]["surface_color"], "#243b53");
        let preview = wallpaper_get_in(&tmp).unwrap();
        assert_eq!(preview["mime"], "image/png");
        assert_eq!(BASE64.decode(preview["image_base64"].as_str().unwrap()).unwrap(), fake_png);
        assert!(s2["wallpaper"].get("image_base64").is_none());

        let s2b = wallpaper_set(&json!({
            "home_layout": "aurora",
            "home_tiles": ["cat", "qci_ambr", "battery", "sms"]
        })).unwrap();
        assert_eq!(s2b["wallpaper"]["home_layout"], "aurora");
        assert_eq!(s2b["wallpaper"]["home_tiles"], json!(["cat", "qci_ambr", "battery", "sms"]));
        assert!(wallpaper_set(&json!({"home_layout": "invalid_theme"})).is_err());
        assert!(wallpaper_set(&json!({"home_tiles": ["cat", "sms"]})).is_err());
        assert!(wallpaper_set(&json!({"home_tiles": ["cat", "sms", "cpu", "bogus"]})).is_err());
        let s2c = wallpaper_set(&json!({"home_tiles": []})).unwrap();
        assert_eq!(s2c["wallpaper"]["home_tiles"], json!([]));

        // Clear restores default
        let s3 = wallpaper_set(&json!({"clear": true})).unwrap();
        assert_eq!(s3["wallpaper"]["custom"], false);
        assert_eq!(s3["wallpaper"]["liquid_glass"], true);
        assert_eq!(s3["wallpaper"]["theme_color"], DEFAULT_THEME_COLOR);
        assert_eq!(s3["wallpaper"]["surface_color"], "#161e2c");
        assert_eq!(s3["wallpaper"]["home_layout"], DEFAULT_HOME_LAYOUT);
        assert_eq!(s3["wallpaper"]["home_tiles"], json!([]));
        assert_eq!(wallpaper_get_in(&tmp).unwrap()["custom"], false);

        // A wrapper can survive long enough to be mistaken for UI by argv
        // substring matching, then fail a directory/font/display preflight.
        // This exercises the actual start API and must return the logged error.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::write(tmp.join(BIN_NAME), b"fixture").unwrap();
            let script = tmp.join(START_SCRIPT);
            fs::write(
                &script,
                b"#!/bin/sh\nsleep 0.3\necho 'preflight refused' >&2\nexit 7\n",
            )
            .unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(start().unwrap_err().contains("preflight refused"));
        }

        let _ = fs::remove_dir_all(&tmp);
        unsafe { std::env::remove_var("ZWRT_DATAD_DEVUI_DIR") };
    }

    #[test]
    fn nes_rom_upload_list_rename_delete_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("zwrt-devui-nes-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // Reject invalid header & path traversal
        assert!(nes_upload_in(
            &tmp,
            &json!({"filename": "../evil.nes", "data_base64": BASE64.encode(b"NES\x1a\x02\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00")})
        ).is_err());
        assert!(nes_upload_in(
            &tmp,
            &json!({"filename": "bad.nes", "data_base64": BASE64.encode(b"NOT_A_VALID_NES_FILE")})
        ).is_err());

        // Valid NROM (Mapper 0, 32KB PRG, 8KB CHR)
        let mut rom = vec![0u8; 16 + 32];
        rom[0..4].copy_from_slice(b"NES\x1a");
        rom[4] = 2; // 32KB PRG
        rom[5] = 1; // 8KB CHR
        rom[6] = 0x41; // Mapper 4 low nibble (MMC3)
        let listed = nes_upload_in(
            &tmp,
            &json!({"filename": "超级玛丽3.nes", "data_base64": BASE64.encode(&rom)}),
        )
        .unwrap();
        assert_eq!(listed["count"], 1);
        assert_eq!(listed["roms"][0]["name"], "超级玛丽3");
        assert_eq!(listed["roms"][0]["mapper"], 4);
        assert_eq!(listed["roms"][0]["prg_kb"], 32);
        assert_eq!(listed["roms"][0]["chr_kb"], 8);

        // Companion save slot 1 detected & moved on rename
        fs::write(tmp.join("roms/超级玛丽3.s1.nessave"), b"save-fixture").unwrap();
        let renamed = nes_rename_in(
            &tmp,
            &json!({"from": "超级玛丽3.nes", "to": "SMB3"}),
        )
        .unwrap();
        assert_eq!(renamed["roms"][0]["file"], "SMB3.nes");
        assert_eq!(renamed["roms"][0]["save_slots"], json!([1]));
        assert!(tmp.join("roms/SMB3.s1.nessave").is_file());

        // Delete removes ROM and companion save
        let after = nes_delete_in(&tmp, &json!({"filename": "SMB3.nes", "delete_saves": true})).unwrap();
        assert_eq!(after["count"], 0);
        assert!(!tmp.join("roms/SMB3.s1.nessave").exists());

        let _ = fs::remove_dir_all(&tmp);
    }
}
