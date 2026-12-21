//! Server-side WebUI theme & wallpaper persistence (`ui-theme.json` + `ui-wallpaper.bin`).
//!
//! Stores theme style, color scheme, accent palette, Liquid Glass tuning, and uploaded
//! wallpaper binary directly on the device (`data_dir`) so every browser/phone sees the
//! exact same appearance without relying on browser `localStorage`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const THEME_FILE: &str = "ui-theme.json";
const WALLPAPER_FILE: &str = "ui-wallpaper.bin";
pub const MAX_WALLPAPER_BYTES: usize = 3 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiTheme {
    #[serde(default = "default_color_scheme")]
    pub color_scheme: String,
    #[serde(default = "default_accent")]
    pub accent: String,
    #[serde(default = "default_style")]
    pub style: String,
    #[serde(default = "default_radius")]
    pub radius: String,
    #[serde(default = "default_bg_mode")]
    pub bg_mode: String,
    #[serde(default)]
    pub bg_url: String,
    #[serde(default)]
    pub wallpaper_version: u64,
    #[serde(default)]
    pub wallpaper_mime: String,
    #[serde(default = "default_glass_opacity")]
    pub glass_opacity: u8,
    #[serde(default = "default_glass_blur")]
    pub glass_blur: u8,
    #[serde(default)]
    pub bg_blur: u8,
    #[serde(default = "default_bg_dim")]
    pub bg_dim: u8,
    #[serde(default = "default_glass_saturate")]
    pub glass_saturate: u16,
    #[serde(default = "default_text_brightness")]
    pub text_brightness: u16,
    #[serde(default = "default_poll_tier")]
    pub poll_tier: String,
}

fn default_color_scheme() -> String {
    "auto".to_owned()
}
fn default_accent() -> String {
    "#3563e7".to_owned()
}
fn default_style() -> String {
    "standard".to_owned()
}
fn default_radius() -> String {
    "md".to_owned()
}
fn default_bg_mode() -> String {
    "none".to_owned()
}
fn default_glass_opacity() -> u8 {
    52
}
fn default_glass_blur() -> u8 {
    14
}
fn default_bg_dim() -> u8 {
    16
}
fn default_glass_saturate() -> u16 {
    190
}
fn default_text_brightness() -> u16 {
    100
}
fn default_poll_tier() -> String {
    "standard".to_owned()
}

impl Default for UiTheme {
    fn default() -> Self {
        Self {
            color_scheme: default_color_scheme(),
            accent: default_accent(),
            style: default_style(),
            radius: default_radius(),
            bg_mode: default_bg_mode(),
            bg_url: String::new(),
            wallpaper_version: 0,
            wallpaper_mime: String::new(),
            glass_opacity: default_glass_opacity(),
            glass_blur: default_glass_blur(),
            bg_blur: 0,
            bg_dim: default_bg_dim(),
            glass_saturate: default_glass_saturate(),
            text_brightness: default_text_brightness(),
            poll_tier: default_poll_tier(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInput {
    pub color_scheme: Option<String>,
    pub accent: Option<String>,
    pub style: Option<String>,
    pub radius: Option<String>,
    pub bg_mode: Option<String>,
    pub bg_url: Option<String>,
    pub glass_opacity: Option<i32>,
    pub glass_blur: Option<i32>,
    pub bg_blur: Option<i32>,
    pub bg_dim: Option<i32>,
    pub glass_saturate: Option<i32>,
    pub text_brightness: Option<i32>,
    pub poll_tier: Option<String>,
    pub clear_wallpaper: Option<bool>,
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1)
}

pub fn normalize_hex(raw: &str) -> Option<String> {
    let s = raw.trim().trim_start_matches('#');
    if s.len() == 3 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut out = String::with_capacity(7);
        out.push('#');
        for ch in s.chars() {
            let lo = ch.to_ascii_lowercase();
            out.push(lo);
            out.push(lo);
        }
        return Some(out);
    }
    if s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(format!("#{}", s.to_ascii_lowercase()));
    }
    None
}

pub fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("image/jpeg");
    }
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some("image/png");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some("image/gif");
    }
    None
}

fn sanitize_theme(t: &mut UiTheme) {
    if !matches!(t.color_scheme.as_str(), "auto" | "light" | "dark") {
        t.color_scheme = default_color_scheme();
    }
    t.accent = normalize_hex(&t.accent).unwrap_or_else(default_accent);
    if !matches!(t.style.as_str(), "standard" | "liquid-glass") {
        t.style = default_style();
    }
    if !matches!(t.radius.as_str(), "sm" | "md" | "lg" | "xl") {
        t.radius = default_radius();
    }
    if !matches!(t.bg_mode.as_str(), "none" | "url" | "upload") {
        t.bg_mode = default_bg_mode();
    }
    let trimmed_url = t.bg_url.trim();
    if trimmed_url.starts_with("http://") || trimmed_url.starts_with("https://") {
        t.bg_url = trimmed_url.chars().take(1024).collect();
    } else {
        t.bg_url.clear();
    }
    t.glass_opacity = t.glass_opacity.clamp(12, 95);
    t.glass_blur = t.glass_blur.clamp(0, 32);
    t.bg_blur = t.bg_blur.clamp(0, 20);
    t.bg_dim = t.bg_dim.clamp(0, 70);
    t.glass_saturate = t.glass_saturate.clamp(100, 240);
    t.text_brightness = t.text_brightness.clamp(70, 180);
    if !matches!(t.poll_tier.as_str(), "fast" | "standard" | "eco") {
        t.poll_tier = default_poll_tier();
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create theme dir failed: {e}"))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| format!("write temp file failed: {e}"))?;
    #[cfg(unix)]
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp, path).map_err(|e| format!("commit file failed: {e}"))?;
    Ok(())
}

pub struct Store {
    theme_path: PathBuf,
    wallpaper_path: PathBuf,
    configured: bool,
    theme: UiTheme,
}

impl Store {
    pub fn load(data_dir: &Path) -> Self {
        let theme_path = data_dir.join(THEME_FILE);
        let wallpaper_path = data_dir.join(WALLPAPER_FILE);
        let (configured, mut theme) = match fs::read_to_string(&theme_path)
            .ok()
            .and_then(|s| serde_json::from_str::<UiTheme>(&s).ok())
        {
            Some(t) => (true, t),
            None => (false, UiTheme::default()),
        };
        sanitize_theme(&mut theme);
        Self {
            theme_path,
            wallpaper_path,
            configured,
            theme,
        }
    }

    fn save_theme(&self) -> Result<(), String> {
        let body = serde_json::to_string_pretty(&self.theme)
            .map_err(|e| format!("serialize theme failed: {e}"))?;
        atomic_write(&self.theme_path, body.as_bytes())
    }

    pub fn view(&self) -> Value {
        let has_wallpaper = self.theme.wallpaper_version > 0 && self.wallpaper_path.is_file();
        json!({
            "configured": self.configured,
            "colorScheme": self.theme.color_scheme,
            "accent": self.theme.accent,
            "style": self.theme.style,
            "radius": self.theme.radius,
            "bgMode": self.theme.bg_mode,
            "bgUrl": self.theme.bg_url,
            "hasWallpaper": has_wallpaper,
            "wallpaperVersion": if has_wallpaper { self.theme.wallpaper_version } else { 0 },
            "glassOpacity": self.theme.glass_opacity,
            "glassBlur": self.theme.glass_blur,
            "bgBlur": self.theme.bg_blur,
            "bgDim": self.theme.bg_dim,
            "glassSaturate": self.theme.glass_saturate,
            "textBrightness": self.theme.text_brightness,
            "pollTier": self.theme.poll_tier,
        })
    }

    pub fn update(&mut self, input: UpdateInput) -> Result<Value, String> {
        let mut next = self.theme.clone();
        if let Some(v) = input.color_scheme {
            next.color_scheme = v.trim().to_ascii_lowercase();
        }
        if let Some(v) = input.accent {
            if let Some(hex) = normalize_hex(&v) {
                next.accent = hex;
            }
        }
        if let Some(v) = input.style {
            next.style = v.trim().to_ascii_lowercase();
        }
        if let Some(v) = input.radius {
            next.radius = v.trim().to_ascii_lowercase();
        }
        if let Some(v) = input.bg_mode {
            next.bg_mode = v.trim().to_ascii_lowercase();
        }
        if let Some(v) = input.bg_url {
            next.bg_url = v;
        }
        if let Some(v) = input.glass_opacity {
            next.glass_opacity = v.clamp(12, 95) as u8;
        }
        if let Some(v) = input.glass_blur {
            next.glass_blur = v.clamp(0, 32) as u8;
        }
        if let Some(v) = input.bg_blur {
            next.bg_blur = v.clamp(0, 20) as u8;
        }
        if let Some(v) = input.bg_dim {
            next.bg_dim = v.clamp(0, 70) as u8;
        }
        if let Some(v) = input.glass_saturate {
            next.glass_saturate = v.clamp(100, 240) as u16;
        }
        if let Some(v) = input.text_brightness {
            next.text_brightness = v.clamp(70, 180) as u16;
        }
        if let Some(v) = input.poll_tier {
            next.poll_tier = v.trim().to_ascii_lowercase();
        }
        if input.clear_wallpaper == Some(true) {
            let _ = fs::remove_file(&self.wallpaper_path);
            next.wallpaper_version = 0;
            next.wallpaper_mime.clear();
            if next.bg_mode == "upload" {
                next.bg_mode = "none".to_owned();
            }
        }
        sanitize_theme(&mut next);
        self.theme = next;
        self.configured = true;
        self.save_theme()?;
        Ok(self.view())
    }

    pub fn save_wallpaper(&mut self, bytes: &[u8]) -> Result<Value, String> {
        if bytes.is_empty() {
            return Err("壁纸文件为空".into());
        }
        if bytes.len() > MAX_WALLPAPER_BYTES {
            return Err("壁纸文件不能超过 3 MB".into());
        }
        let mime = detect_image_mime(bytes)
            .ok_or_else(|| "仅支持 JPG / PNG / WebP / GIF 格式图片".to_owned())?;
        let existing = fs::metadata(&self.wallpaper_path)
            .map(|m| m.len())
            .unwrap_or(0);
        let dir = self
            .wallpaper_path
            .parent()
            .unwrap_or_else(|| Path::new("/"));
        crate::u50_sys::check_storage_headroom(dir, bytes.len() as u64, existing)?;
        atomic_write(&self.wallpaper_path, bytes)?;
        let ver = now_millis().max(self.theme.wallpaper_version.saturating_add(1));
        self.theme.wallpaper_version = ver;
        self.theme.wallpaper_mime = mime.to_owned();
        self.theme.bg_mode = "upload".to_owned();
        self.configured = true;
        self.save_theme()?;
        Ok(self.view())
    }

    pub fn read_wallpaper(&self) -> Option<(Vec<u8>, String)> {
        let bytes = fs::read(&self.wallpaper_path).ok()?;
        let mime = if !self.theme.wallpaper_mime.is_empty() {
            self.theme.wallpaper_mime.clone()
        } else {
            detect_image_mime(&bytes)?.to_owned()
        };
        Some((bytes, mime))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_theme_and_wallpaper_on_disk() {
        let dir = std::env::temp_dir().join(format!("zwrt_ui_theme_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut store = Store::load(&dir);
        assert_eq!(store.view()["configured"], json!(false));

        let v = store
            .update(UpdateInput {
                color_scheme: Some("dark".into()),
                accent: Some("#0af".into()),
                style: Some("liquid-glass".into()),
                glass_opacity: Some(40),
                ..UpdateInput::default()
            })
            .unwrap();
        assert_eq!(v["configured"], json!(true));
        assert_eq!(v["colorScheme"], json!("dark"));
        assert_eq!(v["accent"], json!("#00aaff"));
        assert_eq!(v["style"], json!("liquid-glass"));
        assert_eq!(v["glassOpacity"], json!(40));

        // Reject non-image bytes
        assert!(store.save_wallpaper(b"not an image").is_err());

        // Accept valid PNG magic bytes
        let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        let v2 = store.save_wallpaper(png).unwrap();
        assert_eq!(v2["hasWallpaper"], json!(true));
        assert_eq!(v2["bgMode"], json!("upload"));

        let reloaded = Store::load(&dir);
        assert_eq!(reloaded.view()["hasWallpaper"], json!(true));
        let (bytes, mime) = reloaded.read_wallpaper().unwrap();
        assert_eq!(bytes, png);
        assert_eq!(mime, "image/png");

        let v3 = store
            .update(UpdateInput {
                clear_wallpaper: Some(true),
                ..UpdateInput::default()
            })
            .unwrap();
        assert_eq!(v3["hasWallpaper"], json!(false));
        assert_eq!(v3["bgMode"], json!("none"));
        assert!(store.read_wallpaper().is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
