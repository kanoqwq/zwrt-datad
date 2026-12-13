import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ActionIcon,
  Badge,
  Box,
  Button,
  ColorSwatch,
  Divider,
  Drawer,
  Group,
  SegmentedControl,
  SimpleGrid,
  Slider,
  Stack,
  Switch,
  Text,
  TextInput,
  Tooltip,
  UnstyledButton,
} from "@mantine/core";
import {
  Check,
  Image as ImageIcon,
  Palette,
  RotateCcw,
  Sparkles,
  Trash2,
  Upload,
} from "lucide-react";
import { notify } from "./ui.jsx";

export const THEME_PREFS_KEY = "zwrt-datad-theme-prefs-v1";

export const ACCENT_PRESETS = [
  { name: "经典蓝", hex: "#228be6" },
  { name: "靛蓝", hex: "#4c6ef5" },
  { name: "星云紫", hex: "#7950f2" },
  { name: "玫红", hex: "#e64980" },
  { name: "珊瑚橙", hex: "#f76707" },
  { name: "琥珀金", hex: "#e6a100" },
  { name: "翡翠青", hex: "#12b886" },
  { name: "碧海青", hex: "#15aabf" },
];

export const DEFAULT_THEME_PREFS = {
  colorScheme: "auto", // "auto" | "light" | "dark"
  accent: "#228be6",
  style: "standard", // "standard" | "liquid-glass"
  radius: "md", // "sm" | "md" | "lg" | "xl"
  bgMode: "none", // "none" | "url" | "upload"
  bgUrl: "",
  hasWallpaper: false,
  wallpaperVersion: 0,
  bgDataUrl: "", // transient local preview only before migration
  glassOpacity: 68, // 12..95 (%)
  glassBlur: 18, // 0..32 (px)
  bgBlur: 0, // 0..20 (px)
  bgDim: 16, // 0..70 (%)
  glassSaturate: 170, // 100..240 (%)
  textBrightness: 100, // 70..180 (%)
  pollTier: "standard", // "fast" (3s) | "standard" (5s) | "eco" (10s)
};

export function normalizeHex(raw) {
  const s = String(raw ?? "").trim();
  const m3 = /^#?([0-9a-f]{3})$/i.exec(s);
  if (m3) {
    const [r, g, b] = m3[1].split("");
    return `#${r}${r}${g}${g}${b}${b}`.toLowerCase();
  }
  const m6 = /^#?([0-9a-f]{6})$/i.exec(s);
  if (m6) return `#${m6[1]}`.toLowerCase();
  return null;
}

function hexToRgb(hex) {
  const clean = normalizeHex(hex) ?? DEFAULT_THEME_PREFS.accent;
  const n = parseInt(clean.slice(1), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

function rgbToHex(r, g, b) {
  const clamp = (v) => Math.max(0, Math.min(255, Math.round(v)));
  return (
    "#" +
    [clamp(r), clamp(g), clamp(b)]
      .map((v) => v.toString(16).padStart(2, "0"))
      .join("")
  );
}

function rgbToHsl(r, g, b) {
  r /= 255;
  g /= 255;
  b /= 255;
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  let h = 0;
  let s = 0;
  const l = (max + min) / 2;
  if (max !== min) {
    const d = max - min;
    s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
    switch (max) {
      case r:
        h = (g - b) / d + (g < b ? 6 : 0);
        break;
      case g:
        h = (b - r) / d + 2;
        break;
      default:
        h = (r - g) / d + 4;
        break;
    }
    h /= 6;
  }
  return [h * 360, s * 100, l * 100];
}

function hslToRgb(h, s, l) {
  h = ((h % 360) + 360) % 360;
  s = Math.max(0, Math.min(100, s)) / 100;
  l = Math.max(0, Math.min(100, l)) / 100;
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = l - c / 2;
  let rp = 0,
    gp = 0,
    bp = 0;
  if (h < 60) [rp, gp, bp] = [c, x, 0];
  else if (h < 120) [rp, gp, bp] = [x, c, 0];
  else if (h < 180) [rp, gp, bp] = [0, c, x];
  else if (h < 240) [rp, gp, bp] = [0, x, c];
  else if (h < 300) [rp, gp, bp] = [x, 0, c];
  else [rp, gp, bp] = [c, 0, x];
  return [(rp + m) * 255, (gp + m) * 255, (bp + m) * 255];
}

/** Generate a 10-step Mantine palette (0 = lightest tint, 6 = primary shade, 9 = deepest). */
export function generateBrandScale(hex) {
  const [r, g, b] = hexToRgb(hex);
  const [h, s, l] = rgbToHsl(r, g, b);
  const sat = Math.max(s, 18);
  const baseL = Math.max(36, Math.min(58, l));
  const stops = [
    96,
    90,
    82,
    72,
    63,
    Math.min(60, baseL + 6),
    baseL,
    Math.max(26, baseL - 7),
    Math.max(20, baseL - 14),
    Math.max(14, baseL - 21),
  ];
  return stops.map((lightness, idx) => {
    const shadeSat =
      idx <= 1 ? Math.min(sat, 85) : idx >= 8 ? Math.min(100, sat * 0.92) : sat;
    const [sr, sg, sb] = hslToRgb(h, shadeSat, lightness);
    return rgbToHex(sr, sg, sb);
  });
}

export function sanitizeThemePrefs(parsed) {
  if (!parsed || typeof parsed !== "object") return { ...DEFAULT_THEME_PREFS };
  return {
    ...DEFAULT_THEME_PREFS,
    colorScheme: ["auto", "light", "dark"].includes(parsed.colorScheme)
      ? parsed.colorScheme
      : DEFAULT_THEME_PREFS.colorScheme,
    accent: normalizeHex(parsed.accent) ?? DEFAULT_THEME_PREFS.accent,
    style: parsed.style === "liquid-glass" ? "liquid-glass" : "standard",
    radius: ["sm", "md", "lg", "xl"].includes(parsed.radius)
      ? parsed.radius
      : DEFAULT_THEME_PREFS.radius,
    bgMode: ["none", "url", "upload"].includes(parsed.bgMode)
      ? parsed.bgMode
      : DEFAULT_THEME_PREFS.bgMode,
    bgUrl: typeof parsed.bgUrl === "string" ? parsed.bgUrl.slice(0, 1024) : "",
    hasWallpaper: Boolean(parsed.hasWallpaper),
    wallpaperVersion: Number(parsed.wallpaperVersion) > 0 ? Number(parsed.wallpaperVersion) : 0,
    bgDataUrl:
      typeof parsed.bgDataUrl === "string" &&
      parsed.bgDataUrl.startsWith("data:image/")
        ? parsed.bgDataUrl
        : "",
    glassOpacity: Math.max(
      12,
      Math.min(95, Number(parsed.glassOpacity) || DEFAULT_THEME_PREFS.glassOpacity),
    ),
    glassBlur: Math.max(
      0,
      Math.min(
        32,
        Number.isFinite(Number(parsed.glassBlur))
          ? Number(parsed.glassBlur)
          : DEFAULT_THEME_PREFS.glassBlur,
      ),
    ),
    bgBlur: Math.max(
      0,
      Math.min(
        20,
        Number.isFinite(Number(parsed.bgBlur))
          ? Number(parsed.bgBlur)
          : DEFAULT_THEME_PREFS.bgBlur,
      ),
    ),
    bgDim: Math.max(
      0,
      Math.min(
        70,
        Number.isFinite(Number(parsed.bgDim))
          ? Number(parsed.bgDim)
          : DEFAULT_THEME_PREFS.bgDim,
      ),
    ),
    glassSaturate: Math.max(
      100,
      Math.min(240, Number(parsed.glassSaturate) || DEFAULT_THEME_PREFS.glassSaturate),
    ),
    textBrightness: Math.max(
      70,
      Math.min(
        180,
        Number.isFinite(Number(parsed.textBrightness))
          ? Number(parsed.textBrightness)
          : DEFAULT_THEME_PREFS.textBrightness,
      ),
    ),
    pollTier: ["fast", "standard", "eco"].includes(parsed.pollTier)
      ? parsed.pollTier
      : DEFAULT_THEME_PREFS.pollTier,
  };
}

export function readLegacyLocalTheme() {
  try {
    const raw = localStorage.getItem(THEME_PREFS_KEY);
    const scheme = localStorage.getItem("mantine-color-scheme-value");
    if (!raw && !scheme) return null;
    const parsed = raw ? JSON.parse(raw) : {};
    if (scheme && ["light", "dark", "auto"].includes(scheme) && !parsed.colorScheme) {
      parsed.colorScheme = scheme;
    }
    return sanitizeThemePrefs(parsed);
  } catch {
    return null;
  }
}

export function clearLegacyLocalTheme() {
  try {
    localStorage.removeItem(THEME_PREFS_KEY);
    localStorage.removeItem("mantine-color-scheme-value");
  } catch {
    // ignore storage errors
  }
}

function apiRootUrl() {
  if (typeof location === "undefined") return new URL("http://localhost/");
  return new URL("../", new URL("./", location.href));
}

export function getServerWallpaperUrl(prefs) {
  if (!prefs?.hasWallpaper || !prefs?.wallpaperVersion) return "";
  return new URL(
    `ui-theme/wallpaper?v=${encodeURIComponent(String(prefs.wallpaperVersion))}`,
    apiRootUrl(),
  ).href;
}

export async function fetchServerTheme() {
  const url = new URL("ui-theme", apiRootUrl());
  const res = await fetch(url, { cache: "no-store", credentials: "omit" });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  const data = await res.json();
  return {
    configured: Boolean(data?.configured),
    prefs: sanitizeThemePrefs(data),
  };
}

export function toServerThemePayload(prefs, extra = {}) {
  return {
    colorScheme: prefs.colorScheme || "auto",
    accent: prefs.accent,
    style: prefs.style,
    radius: prefs.radius,
    bgMode: prefs.bgMode,
    bgUrl: prefs.bgUrl || "",
    glassOpacity: prefs.glassOpacity,
    glassBlur: prefs.glassBlur,
    bgBlur: prefs.bgBlur,
    bgDim: prefs.bgDim,
    glassSaturate: prefs.glassSaturate,
    textBrightness: prefs.textBrightness,
    pollTier: prefs.pollTier,
    ...extra,
  };
}

export function dataUrlToBlob(dataUrl) {
  const comma = dataUrl.indexOf(",");
  if (comma < 0) throw new Error("无效的图片数据");
  const header = dataUrl.slice(0, comma);
  const mime = /^data:([^;]+);base64$/i.exec(header)?.[1] || "image/jpeg";
  const bin = atob(dataUrl.slice(comma + 1));
  const arr = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) arr[i] = bin.charCodeAt(i);
  return new Blob([arr], { type: mime });
}

export function hasActiveBackground(prefs) {
  if (!prefs) return false;
  if (prefs.bgMode === "url" && /^https?:\/\//i.test(prefs.bgUrl.trim())) return true;
  if (prefs.bgMode === "upload") {
    if (prefs.hasWallpaper && prefs.wallpaperVersion > 0) return true;
    if (prefs.bgDataUrl?.startsWith("data:image/")) return true;
  }
  return false;
}

export function isGlassActive(prefs) {
  return prefs?.style === "liquid-glass" || hasActiveBackground(prefs);
}

/** Sync CSS custom properties & root data attributes for accent, Liquid Glass, and wallpaper. */
export function applyThemePrefsToDom(prefs) {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  root.dataset.pollTier = prefs.pollTier || "standard";
  const scale = generateBrandScale(prefs.accent);
  const [r, g, b] = hexToRgb(scale[6]);
  const [r5, g5, b5] = hexToRgb(scale[5]);

  root.style.setProperty("--accent", scale[6]);
  root.style.setProperty("--accent-light", scale[4]);
  root.style.setProperty("--accent-deep", scale[7]);
  root.style.setProperty("--accent-rgb", `${r}, ${g}, ${b}`);
  root.style.setProperty("--accent-soft-rgb", `${r5}, ${g5}, ${b5}`);

  const radiusMap = {
    sm: ["8px", "10px"],
    md: ["10px", "14px"],
    lg: ["13px", "18px"],
    xl: ["16px", "22px"],
  };
  const [ctrlRad, panelRad] = radiusMap[prefs.radius] ?? radiusMap.md;
  root.style.setProperty("--theme-control-radius", ctrlRad);
  root.style.setProperty("--theme-panel-radius", panelRad);

  const glass = isGlassActive(prefs);
  const liquid = prefs.style === "liquid-glass";
  const hasBg = hasActiveBackground(prefs);

  root.dataset.themeStyle = liquid ? "liquid-glass" : "standard";
  root.dataset.themeGlass = glass ? "on" : "off";
  root.dataset.themeBg = hasBg ? "on" : "off";

  const alpha = (prefs.glassOpacity / 100).toFixed(2);
  const sidebarAlpha = Math.min(0.94, prefs.glassOpacity / 100 + (liquid ? 0.04 : 0.06)).toFixed(2);
  const headerAlpha = Math.min(0.92, prefs.glassOpacity / 100 + (liquid ? 0.02 : 0.04)).toFixed(2);
  const overlayAlpha = Math.min(0.74, Math.max(0.42, prefs.glassOpacity / 100 + 0.14)).toFixed(2);
  const overlayBlur = Math.max(20, prefs.glassBlur + 8);
  const chromeBlur = prefs.glassBlur + 4;
  const overlaySaturate = Math.max(185, prefs.glassSaturate);
  root.style.setProperty("--glass-alpha", alpha);
  root.style.setProperty("--glass-sidebar-alpha", sidebarAlpha);
  root.style.setProperty("--glass-header-alpha", headerAlpha);
  root.style.setProperty("--glass-overlay-alpha", overlayAlpha);
  root.style.setProperty("--glass-overlay-blur", `${overlayBlur}px`);
  root.style.setProperty("--glass-chrome-blur", `${chromeBlur}px`);
  root.style.setProperty("--glass-overlay-saturate", `${overlaySaturate}%`);
  root.style.setProperty("--glass-blur", `${prefs.glassBlur}px`);
  root.style.setProperty("--glass-saturate", `${prefs.glassSaturate}%`);
  root.style.setProperty("--bg-blur", `${prefs.bgBlur}px`);
  root.style.setProperty("--bg-dim", (prefs.bgDim / 100).toFixed(2));

  const tb = Math.max(70, Math.min(180, Number(prefs.textBrightness) || 100));
  if (tb > 100) {
    const t = (tb - 100) / 80;
    root.dataset.textBoost = "up";
    root.style.setProperty("--tb-ink-mix", `${Math.round(t * 100)}%`);
    root.style.setProperty("--tb-sub-mix", `${Math.round(t * 88)}%`);
    root.style.setProperty("--tb-shadow-alpha", (t * 0.65).toFixed(2));
    root.style.setProperty("--glass-disabled-alpha", (0.45 + t * 0.18).toFixed(2));
  } else if (tb < 100) {
    const t = (100 - tb) / 30;
    root.dataset.textBoost = "down";
    root.style.setProperty("--tb-dim-mix", `${Math.round(t * 34)}%`);
    root.style.removeProperty("--tb-shadow-alpha");
    root.style.removeProperty("--glass-disabled-alpha");
  } else {
    root.dataset.textBoost = "off";
    root.style.removeProperty("--tb-ink-mix");
    root.style.removeProperty("--tb-sub-mix");
    root.style.removeProperty("--tb-dim-mix");
    root.style.removeProperty("--tb-shadow-alpha");
    root.style.removeProperty("--glass-disabled-alpha");
  }
}

/** Lightweight rAF-throttled specular pointer reflection for Liquid Glass cards (zero React re-renders). */
function useLiquidGlassGlint(enabled) {
  useEffect(() => {
    if (!enabled || typeof window === "undefined") return;
    if (window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches) return;
    if (window.matchMedia?.("(hover: none)")?.matches) return;

    let raf = 0;
    let activeEl = null;
    let lastX = 0;
    let lastY = 0;

    const clearActive = () => {
      if (activeEl) {
        activeEl.style.removeProperty("--lg-px");
        activeEl.style.removeProperty("--lg-py");
        activeEl.style.removeProperty("--lg-hover");
        activeEl = null;
      }
    };

    const flush = () => {
      raf = 0;
      const hit = document
        .elementFromPoint(lastX, lastY)
        ?.closest?.(".panel, .overview-summary, .overview-metrics");
      if (hit !== activeEl) {
        clearActive();
        activeEl = hit || null;
      }
      if (!activeEl) return;
      const rect = activeEl.getBoundingClientRect();
      if (!rect.width || !rect.height) return;
      const px = ((lastX - rect.left) / rect.width) * 100;
      const py = ((lastY - rect.top) / rect.height) * 100;
      activeEl.style.setProperty("--lg-px", `${px.toFixed(1)}%`);
      activeEl.style.setProperty("--lg-py", `${py.toFixed(1)}%`);
      activeEl.style.setProperty("--lg-hover", "1");
    };

    const onMove = (e) => {
      lastX = e.clientX;
      lastY = e.clientY;
      if (!raf) raf = window.requestAnimationFrame(flush);
    };

    window.addEventListener("pointermove", onMove, { passive: true });
    window.addEventListener("pointerleave", clearActive, { passive: true });
    window.addEventListener("blur", clearActive, { passive: true });
    return () => {
      if (raf) window.cancelAnimationFrame(raf);
      clearActive();
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerleave", clearActive);
      window.removeEventListener("blur", clearActive);
    };
  }, [enabled]);
}

/** Persistent fixed global backdrop layer (only renders when a custom URL or uploaded image is set). */
export function ThemeBackdrop({ prefs }) {
  useLiquidGlassGlint(prefs?.style === "liquid-glass");
  if (!hasActiveBackground(prefs)) return null;

  let bgImage = "";
  if (prefs.bgMode === "url" && /^https?:\/\//i.test(prefs.bgUrl.trim())) {
    const safeUrl = prefs.bgUrl.trim().replace(/["'()\\\n\r]/g, "");
    bgImage = `url("${safeUrl}")`;
  } else if (prefs.bgMode === "upload") {
    const serverUrl = getServerWallpaperUrl(prefs);
    if (serverUrl) {
      bgImage = `url("${serverUrl}")`;
    } else if (prefs.bgDataUrl?.startsWith("data:image/")) {
      bgImage = `url("${prefs.bgDataUrl}")`;
    }
  }
  if (!bgImage) return null;

  return (
    <div className="theme-backdrop" aria-hidden="true">
      <div
        className="theme-backdrop-media"
        style={{
          backgroundImage: bgImage,
          filter: prefs.bgBlur > 0 ? `blur(${prefs.bgBlur}px)` : undefined,
          transform: prefs.bgBlur > 0 ? "scale(1.06)" : undefined,
        }}
      />
      <div className="theme-backdrop-scrim" />
    </div>
  );
}

function compressImageToBlob(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error("读取图片失败"));
    reader.onload = () => {
      const img = new window.Image();
      img.onerror = () => reject(new Error("图片格式不支持"));
      img.onload = () => {
        const maxSide = 1920;
        const scale = Math.min(1, maxSide / Math.max(img.width, img.height));
        const w = Math.max(1, Math.round(img.width * scale));
        const h = Math.max(1, Math.round(img.height * scale));
        const canvas = document.createElement("canvas");
        canvas.width = w;
        canvas.height = h;
        const ctx = canvas.getContext("2d");
        ctx.drawImage(img, 0, 0, w, h);
        const encode = (quality) =>
          new Promise((res, rej) =>
            canvas.toBlob(
              (b) => (b ? res(b) : rej(new Error("图片压缩失败"))),
              "image/jpeg",
              quality,
            ),
          );
        encode(0.86)
          .then((b) => (b.size > 2.4 * 1024 * 1024 ? encode(0.72) : b))
          .then(resolve, reject);
      };
      img.src = String(reader.result || "");
    };
    reader.readAsDataURL(file);
  });
}

export function ThemeStudioButton({ prefs, online, onClick }) {
  return (
    <Tooltip label="主题与外观设置">
      <UnstyledButton
        type="button"
        className="theme-studio-trigger"
        aria-label="打开主题与外观设置"
        onClick={onClick}
      >
        <span
          className="theme-studio-dot"
          style={{ background: prefs.accent }}
        />
        <Palette size={15} />
        <Text fz={12} fw={500} visibleFrom="xs">
          主题
        </Text>
        {!online && (
          <span
            className="status-dot offline"
            title="设备连接中断"
            style={{ marginLeft: 2 }}
          />
        )}
      </UnstyledButton>
    </Tooltip>
  );
}

export function ThemeStudioDrawer({
  opened,
  onClose,
  prefs,
  onChange,
  onUploadWallpaper,
  onClearWallpaper,
  onReset,
  canSave = false,
  isDark = false,
}) {
  const [hexDraft, setHexDraft] = useState(prefs.accent);
  const [urlDraft, setUrlDraft] = useState(prefs.bgUrl);
  const [uploading, setUploading] = useState(false);
  const fileRef = useRef(null);

  useEffect(() => {
    setHexDraft(prefs.accent);
  }, [prefs.accent]);

  useEffect(() => {
    setUrlDraft(prefs.bgUrl);
  }, [prefs.bgUrl]);

  const glassOn = useMemo(() => isGlassActive(prefs), [prefs]);
  const wallpaperPreview = getServerWallpaperUrl(prefs) || prefs.bgDataUrl || "";

  function patch(partial) {
    onChange({ ...prefs, ...partial });
  }

  async function handleFileSelect(e) {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    if (!file.type.startsWith("image/")) {
      notify("请选择图片文件（JPG / PNG / WebP）", true);
      return;
    }
    if (!canSave || !onUploadWallpaper) {
      notify("请先登录设备后再上传壁纸到服务器", true);
      return;
    }
    setUploading(true);
    try {
      const blob = await compressImageToBlob(file);
      await onUploadWallpaper(blob);
      notify("壁纸已上传并保存到设备，其他浏览器将自动同步", false);
    } catch (err) {
      notify(err?.message || "上传壁纸失败", true);
    } finally {
      setUploading(false);
    }
  }

  function applyUrlBg() {
    const u = urlDraft.trim();
    if (!/^https?:\/\//i.test(u)) {
      notify("请输入 http:// 或 https:// 开头的图片地址", true);
      return;
    }
    patch({ bgMode: "url", bgUrl: u });
    notify("已应用网络背景图", false);
  }

  return (
    <Drawer
      opened={opened}
      onClose={onClose}
      position="right"
      size={380}
      padding="lg"
      lockScroll={false}
      title={
        <Group gap={8} wrap="nowrap">
          <Palette size={17} />
          <Text fw={600} size="sm">
            主题与外观工坊
          </Text>
          {prefs.style === "liquid-glass" && (
            <Badge size="xs" variant="light">
              液态玻璃
            </Badge>
          )}
        </Group>
      }
      overlayProps={{ backgroundOpacity: 0.24, blur: 2 }}
      classNames={{ content: "theme-studio-drawer" }}
    >
      <Stack gap="lg" pb="md">
        {/* 1. 界面风格 */}
        <Stack gap="xs">
          <Group justify="space-between">
            <Text size="xs" fw={600} c="dimmed">
              界面质感
            </Text>
            <Text size="xs" c="dimmed">
              独立于日/夜模式
            </Text>
          </Group>
          <SimpleGrid cols={2} spacing="xs">
            <UnstyledButton
              className={
                "theme-style-card" + (prefs.style === "standard" ? " is-active" : "")
              }
              onClick={() => patch({ style: "standard" })}
            >
              <Stack gap={4}>
                <Group justify="space-between">
                  <Text size="xs" fw={600}>
                    标准简约
                  </Text>
                  {prefs.style === "standard" && <Check size={13} />}
                </Group>
                <Text size="11px" c="dimmed" lh={1.35}>
                  清晰实体卡片，文字极致锐利
                </Text>
              </Stack>
            </UnstyledButton>
            <UnstyledButton
              className={
                "theme-style-card" +
                (prefs.style === "liquid-glass" ? " is-active" : "")
              }
              onClick={() =>
                patch({
                  style: "liquid-glass",
                  glassOpacity: prefs.glassOpacity >= 60 ? 38 : prefs.glassOpacity,
                  glassBlur: prefs.glassBlur < 8 || prefs.glassBlur > 22 ? 14 : prefs.glassBlur,
                  glassSaturate: prefs.glassSaturate < 180 ? 195 : prefs.glassSaturate,
                  radius: prefs.radius === "sm" || prefs.radius === "md" ? "lg" : prefs.radius,
                })
              }
            >
              <Stack gap={4}>
                <Group justify="space-between">
                  <Group gap={4}>
                    <Sparkles size={13} />
                    <Text size="xs" fw={600}>
                      液态玻璃
                    </Text>
                  </Group>
                  {prefs.style === "liquid-glass" && <Check size={13} />}
                </Group>
                <Text size="11px" c="dimmed" lh={1.35}>
                  菲涅尔折射亮边 + 高透光学玻璃 + 随动反光
                </Text>
              </Stack>
            </UnstyledButton>
          </SimpleGrid>
        </Stack>

        <Divider />

        {/* 2. 主题强调色 + 自由调色板 */}
        <Stack gap="xs">
          <Group justify="space-between">
            <Text size="xs" fw={600} c="dimmed">
              主题强调色
            </Text>
            <Text size="xs" c="dimmed" ff="monospace">
              {prefs.accent.toUpperCase()}
            </Text>
          </Group>
          <Group gap={8} wrap="wrap">
            {ACCENT_PRESETS.map((c) => {
              const active = prefs.accent.toLowerCase() === c.hex.toLowerCase();
              return (
                <Tooltip key={c.hex} label={c.name} withArrow>
                  <ColorSwatch
                    component="button"
                    type="button"
                    color={c.hex}
                    size={28}
                    aria-label={c.name}
                    style={{
                      cursor: "pointer",
                      color: "#fff",
                      outline: active ? `2px solid ${c.hex}` : "none",
                      outlineOffset: 2,
                    }}
                    onClick={() => patch({ accent: c.hex })}
                  >
                    {active && <Check size={13} strokeWidth={2.6} />}
                  </ColorSwatch>
                </Tooltip>
              );
            })}
          </Group>
          <Group gap="xs" align="center" mt={4}>
            <label className="theme-color-picker-wrap" title="打开系统调色板">
              <input
                type="color"
                value={prefs.accent}
                aria-label="自定义主题色"
                onChange={(e) => {
                  const hex = normalizeHex(e.target.value);
                  if (hex) patch({ accent: hex });
                }}
              />
              <span
                className="theme-color-picker-swatch"
                style={{ background: prefs.accent }}
              />
            </label>
            <TextInput
              size="xs"
              style={{ flex: 1 }}
              value={hexDraft}
              placeholder="#228be6"
              aria-label="十六进制颜色值"
              onChange={(e) => {
                const v = e.currentTarget.value;
                setHexDraft(v);
                const valid = normalizeHex(v);
                if (valid) patch({ accent: valid });
              }}
            />
          </Group>
        </Stack>

        {/* 3. 圆角风格 */}
        <Stack gap={6}>
          <Text size="xs" fw={600} c="dimmed">
            卡片圆角
          </Text>
          <SegmentedControl
            size="xs"
            fullWidth
            value={prefs.radius}
            onChange={(v) => patch({ radius: v })}
            data={[
              { label: "紧致", value: "sm" },
              { label: "标准", value: "md" },
              { label: "柔和", value: "lg" },
              { label: "超大", value: "xl" },
            ]}
          />
        </Stack>

        <Divider />

        {/* 4. 全局主题背景 */}
        <Stack gap="xs">
          <Group justify="space-between">
            <Group gap={6}>
              <ImageIcon size={14} />
              <Text size="xs" fw={600} c="dimmed">
                全局背景图片
              </Text>
            </Group>
            {hasActiveBackground(prefs) && (
              <Badge size="xs" variant="light" color="teal">
                自动毛玻璃
              </Badge>
            )}
          </Group>
          <SegmentedControl
            size="xs"
            fullWidth
            value={prefs.bgMode}
            onChange={(v) => patch({ bgMode: v })}
            data={[
              { label: "无背景", value: "none" },
              { label: "图片链接", value: "url" },
              { label: "本地上传", value: "upload" },
            ]}
          />

          {prefs.bgMode === "url" && (
            <Group gap="xs" mt={4} align="flex-end">
              <TextInput
                size="xs"
                style={{ flex: 1 }}
                placeholder="https://example.com/wallpaper.jpg"
                value={urlDraft}
                onChange={(e) => setUrlDraft(e.currentTarget.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") applyUrlBg();
                }}
              />
              <Button size="xs" variant="light" onClick={applyUrlBg}>
                应用
              </Button>
            </Group>
          )}

          {prefs.bgMode === "upload" && (
            <Stack gap="xs" mt={4}>
              <input
                ref={fileRef}
                type="file"
                accept="image/*"
                style={{ display: "none" }}
                onChange={handleFileSelect}
              />
              <Group gap="xs">
                <Button
                  size="xs"
                  variant="light"
                  leftSection={<Upload size={13} />}
                  loading={uploading}
                  onClick={() => fileRef.current?.click()}
                  style={{ flex: 1 }}
                >
                  {wallpaperPreview ? "更换壁纸图片" : "上传壁纸到设备"}
                </Button>
                {wallpaperPreview && (
                  <Tooltip label="清除已上传壁纸">
                    <ActionIcon
                      size="md"
                      variant="subtle"
                      color="red"
                      aria-label="清除已上传壁纸"
                      onClick={() => {
                        if (onClearWallpaper) onClearWallpaper();
                        else patch({ bgDataUrl: "", hasWallpaper: false, wallpaperVersion: 0, bgMode: "none" });
                      }}
                    >
                      <Trash2 size={14} />
                    </ActionIcon>
                  </Tooltip>
                )}
              </Group>
              {wallpaperPreview && (
                <div
                  className="wallpaper-upload-preview"
                  style={{ backgroundImage: `url("${wallpaperPreview}")` }}
                />
              )}
              <Text size="11px" c="dimmed">
                {canSave
                  ? "主题、日夜模式与壁纸统一保存在设备端（/cache），换手机或浏览器自动同步。"
                  : "当前为登录前预览，登录后即可将主题与壁纸保存到设备端。"}
              </Text>
            </Stack>
          )}
        </Stack>

        {/* 5. 字体亮度 & 毛玻璃通透度调节 */}
        <Divider />
        <Stack gap="sm">
          <Group justify="space-between">
            <Text size="xs" fw={600} c="dimmed">
              {glassOn ? "字体亮度与毛玻璃调节" : "字体亮度与对比度"}
            </Text>
            <Badge size="xs" variant="dot">
              实时预览
            </Badge>
          </Group>

          <Box>
            <Group justify="space-between" mb={4}>
              <Text size="xs">
                {isDark ? "字体亮度（增强背景文字对比度）" : "字体对比度（加深文字清晰度）"}
              </Text>
              <Text size="xs" c="dimmed" ff="monospace">
                {prefs.textBrightness ?? 100}%
              </Text>
            </Group>
            <Slider
              size="xs"
              min={70}
              max={180}
              step={5}
              value={prefs.textBrightness ?? 100}
              onChange={(v) => patch({ textBrightness: v })}
            />
          </Box>

          {glassOn && (
            <>
              <Box>
                <Group justify="space-between" mb={4}>
                  <Text size="xs">卡片不透明度</Text>
                  <Text size="xs" c="dimmed" ff="monospace">
                    {prefs.glassOpacity}%
                  </Text>
                </Group>
                <Slider
                  size="xs"
                  min={12}
                  max={95}
                  step={1}
                  value={prefs.glassOpacity}
                  onChange={(v) => patch({ glassOpacity: v })}
                />
              </Box>

              <Box>
                <Group justify="space-between" mb={4}>
                  <Text size="xs">毛玻璃模糊强度</Text>
                  <Text size="xs" c="dimmed" ff="monospace">
                    {prefs.glassBlur} px
                  </Text>
                </Group>
                <Slider
                  size="xs"
                  min={0}
                  max={32}
                  step={1}
                  value={prefs.glassBlur}
                  onChange={(v) => patch({ glassBlur: v })}
                />
              </Box>

              <Box>
                <Group justify="space-between" mb={4}>
                  <Text size="xs">玻璃色彩饱和度</Text>
                  <Text size="xs" c="dimmed" ff="monospace">
                    {prefs.glassSaturate}%
                  </Text>
                </Group>
                <Slider
                  size="xs"
                  min={100}
                  max={240}
                  step={5}
                  value={prefs.glassSaturate}
                  onChange={(v) => patch({ glassSaturate: v })}
                />
              </Box>

              {hasActiveBackground(prefs) && (
                <>
                  <Box>
                    <Group justify="space-between" mb={4}>
                      <Text size="xs">背景柔化遮罩（提升文字可读性）</Text>
                      <Text size="xs" c="dimmed" ff="monospace">
                        {prefs.bgDim}%
                      </Text>
                    </Group>
                    <Slider
                      size="xs"
                      min={0}
                      max={70}
                      step={2}
                      value={prefs.bgDim}
                      onChange={(v) => patch({ bgDim: v })}
                    />
                  </Box>

                  <Box>
                    <Group justify="space-between" mb={4}>
                      <Text size="xs">背景景深模糊</Text>
                      <Text size="xs" c="dimmed" ff="monospace">
                        {prefs.bgBlur} px
                      </Text>
                    </Group>
                    <Slider
                      size="xs"
                      min={0}
                      max={20}
                      step={1}
                      value={prefs.bgBlur}
                      onChange={(v) => patch({ bgBlur: v })}
                    />
                  </Box>
                </>
              )}
            </>
          )}
        </Stack>

        <Divider />

        <Stack gap="xs">
          <Group justify="space-between">
            <Text size="xs" fw={600} c="dimmed">
              数据刷新档位
            </Text>
            <Text size="xs" c="dimmed">
              {prefs.pollTier === "fast"
                ? "快（3 秒）"
                : prefs.pollTier === "eco"
                  ? "省电（10 秒）"
                  : "标准（5 秒）"}
            </Text>
          </Group>
          <SegmentedControl
            size="xs"
            fullWidth
            value={prefs.pollTier || "standard"}
            onChange={(v) => patch({ pollTier: v })}
            data={[
              { label: "快 · 3s", value: "fast" },
              { label: "标准 · 5s", value: "standard" },
              { label: "省电 · 10s", value: "eco" },
            ]}
          />
        </Stack>

        <Divider />

        <Group justify="space-between">
          <Switch
            size="xs"
            label="快捷开启液态玻璃"
            checked={prefs.style === "liquid-glass"}
            onChange={(e) => {
              const on = e.currentTarget.checked;
              if (on) {
                patch({
                  style: "liquid-glass",
                  glassOpacity: prefs.glassOpacity >= 60 ? 38 : prefs.glassOpacity,
                  glassBlur: prefs.glassBlur < 8 || prefs.glassBlur > 22 ? 14 : prefs.glassBlur,
                  glassSaturate: prefs.glassSaturate < 180 ? 195 : prefs.glassSaturate,
                  radius: prefs.radius === "sm" || prefs.radius === "md" ? "lg" : prefs.radius,
                });
              } else {
                patch({ style: "standard" });
              }
            }}
          />
          <Button
            size="xs"
            variant="default"
            leftSection={<RotateCcw size={13} />}
            onClick={() => {
              onReset();
              notify("已恢复默认主题外观", false);
            }}
          >
            恢复默认
          </Button>
        </Group>
      </Stack>
    </Drawer>
  );
}
