import React, { useEffect, useRef, useState } from "react";
import {
  ActionIcon,
  Alert,
  Badge,
  Box,
  Button,
  ColorInput,
  Divider,
  Group,
  Loader,
  Select,
  Slider,
  Stack,
  Switch,
  Table,
  Text,
  TextInput,
  Tooltip,
} from "@mantine/core";
import {
  ArrowLeft,
  ArrowRight,
  Check,
  Gamepad2,
  Image as ImageIcon,
  LayoutGrid,
  Monitor,
  Pencil,
  Play,
  RotateCcw,
  Square,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { formatBytes } from "../core.js";
import { useOperation, usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { InfoGrid, Panel, notify, useServices } from "./ui.jsx";

const SCREEN_W = 240;
const SCREEN_H = 320;

const HOME_TILE_OPTIONS = [
  { value: "month_data", label: "本月用量（点击进流量）" },
  { value: "day_data", label: "日用量（点击进流量）" },
  { value: "memory", label: "内存占用（点击进系统）" },
  { value: "temps", label: "温度 · 主 CPU 副电池（点击进系统）" },
  { value: "cpu", label: "CPU 占用率与温度（点击进系统）" },
  { value: "qci_ambr", label: "QCI 与 AMBR 速率（点击进信号）" },
  { value: "signal", label: "信号强度与频段（点击进信号）" },
  { value: "clients", label: "Wi-Fi 连接数量（点击进设备）" },
  { value: "battery", label: "电池信息 · 功率/电压/电流（点击进电池）" },
  { value: "uptime", label: "运行时长（点击进系统）" },
  { value: "cat", label: "养猫状态 · 节点/设备/开关（点击进养猫）" },
  { value: "sms", label: "短信状态 · 未读数（点击进短信）" },
];

const LAYOUT_DEFAULT_TILES = {
  amoled: ["signal", "clients", "cpu", "month_data"],
  aurora: ["cpu", "clients", "month_data", "signal"],
  nord: ["memory", "signal", "cpu", "month_data"],
  zen: ["clients", "month_data", "cpu", "uptime"],
  catppuccin: ["month_data", "signal", "memory", "clients"],
};

const SLOT_POSITIONS = ["左上 · #1", "右上 · #2", "左下 · #3", "右下 · #4"];

const HOME_LAYOUT_PRESETS = [
  {
    id: "classic",
    name: "经典表盘",
    desc: "圆形电量时钟环 · 今日/本月双卡",
    bg: "radial-gradient(circle at 50% 38%, #19344c 0%, #0c1626 55%, #070c15 88%)",
    cardBg: "rgba(22,30,44,0.72)",
    cardBorder: "rgba(56,208,255,0.28)",
    accent: "#38d0ff",
    accent2: "#ff7ac8",
    surface: "#161e2c",
    hero: "classic",
    tiles: ["#38d0ff", "#ff7ac8"],
  },
  {
    id: "amoled",
    name: "AMOLED",
    desc: "纯黑居中时钟 · 波形 · 信号/连接/处理器/用量",
    bg: "#000000",
    cardBg: "#0b0e12",
    cardBorder: "rgba(255,255,255,0.14)",
    accent: "#34d399",
    accent2: "#f59e0b",
    surface: "#0d1117",
    hero: "center",
    tiles: ["#f59e0b", "#fbbf24", "#34d399", "#2dd4bf"],
  },
  {
    id: "aurora",
    name: "Aurora",
    desc: "深青极光 · 右刻度电量环 · 波形 · 2×2 指标",
    bg: "radial-gradient(circle at 75% 18%, #0f4348 0%, #072126 55%, #041216 92%)",
    cardBg: "rgba(11,36,41,0.82)",
    cardBorder: "rgba(45,212,191,0.28)",
    accent: "#2dd4bf",
    accent2: "#a78bfa",
    surface: "#0b2429",
    hero: "right-ring",
    tiles: ["#2dd4bf", "#a78bfa", "#34d399", "#a78bfa"],
  },
  {
    id: "nord",
    name: "Nord",
    desc: "北欧灰蓝 · 右电量环竖分割 · 内存/信号/CPU/用量",
    bg: "#242a35",
    cardBg: "#2e3440",
    cardBorder: "rgba(136,192,208,0.26)",
    accent: "#88c0d0",
    accent2: "#ebcb8b",
    surface: "#2e3440",
    hero: "right-ring-div",
    tiles: ["#d08770", "#ebcb8b", "#88c0d0", "#a3be8c"],
  },
  {
    id: "zen",
    name: "Zen",
    desc: "森林暗绿 · 居中时钟 · 连接/用量/处理器/已运行",
    bg: "radial-gradient(circle at 60% 24%, #233122 0%, #141c14 55%, #0d120d 92%)",
    cardBg: "rgba(25,34,25,0.84)",
    cardBorder: "rgba(163,190,140,0.25)",
    accent: "#a3be8c",
    accent2: "#d8b980",
    surface: "#192219",
    hero: "center",
    tiles: ["#d8b980", "#a3be8c", "#a3be8c", "#c8d6a0"],
  },
  {
    id: "catppuccin",
    name: "Catppuccin",
    desc: "莫兰迪紫 · 粗弧电量环竖分割 · 用量/信号/内存/连接",
    bg: "radial-gradient(circle at 30% 18%, #2b2042 0%, #1c172b 55%, #141120 92%)",
    cardBg: "rgba(38,31,56,0.86)",
    cardBorder: "rgba(203,166,247,0.28)",
    accent: "#cba6f7",
    accent2: "#f5c2e7",
    surface: "#261f38",
    hero: "left-ring-thick",
    tiles: ["#cba6f7", "#f5c2e7", "#f38ba8", "#94e2d5"],
  },
];

function HomeLayoutMockup({ preset }) {
  return (
    <Box
      style={{
        width: "100%",
        aspectRatio: "3 / 4",
        borderRadius: 10,
        background: preset.bg,
        padding: 7,
        display: "flex",
        flexDirection: "column",
        gap: 5,
        position: "relative",
        overflow: "hidden",
        color: "#f2f6fa",
        userSelect: "none",
      }}
    >
      {/* Mini status bar */}
      <Box style={{ display: "flex", justifyContent: "space-between", alignItems: "center", fontSize: 7, opacity: 0.72, lineHeight: 1 }}>
        <span>07:35</span>
        <span>5G · 62%</span>
      </Box>

      {preset.hero === "classic" ? (
        <>
          <Box style={{ flex: 1, display: "flex", alignItems: "center", justifyContent: "center" }}>
            <Box
              style={{
                width: "74%",
                aspectRatio: "1 / 1",
                borderRadius: "50%",
                border: `2px solid ${preset.accent}`,
                background: preset.cardBg,
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                justifyContent: "center",
                gap: 2,
              }}
            >
              <span style={{ fontSize: 15, fontWeight: 700, lineHeight: 1 }}>07:35</span>
              <span style={{ fontSize: 6.5, opacity: 0.72 }}>5G 中国移动</span>
              <span style={{ fontSize: 6, color: preset.accent }}>↓23M ↑3.1M</span>
            </Box>
          </Box>
          <Box style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 4 }}>
            {["今日", "本月"].map((lbl, idx) => (
              <Box key={lbl} style={{ borderRadius: 6, padding: "4px 5px", background: preset.cardBg, border: `1px solid ${preset.cardBorder}` }}>
                <div style={{ fontSize: 6, opacity: 0.65 }}>{lbl}</div>
                <div style={{ fontSize: 7.5, fontWeight: 700, color: idx === 0 ? "#f2f6fa" : preset.accent }}>{idx === 0 ? "1.2G" : "17.4G"}</div>
              </Box>
            ))}
          </Box>
        </>
      ) : (
        <>
          {/* Hero block */}
          {preset.hero === "center" ? (
            <Box style={{ textAlign: "center", padding: "3px 0 2px" }}>
              <div style={{ fontSize: 16, fontWeight: 700, lineHeight: 1.05, letterSpacing: 0.5 }}>07:35</div>
              <div style={{ fontSize: 6.5, opacity: 0.65, marginTop: 1 }}>12月25日 周五</div>
              <div style={{ fontSize: 6.5, fontWeight: 700, color: preset.accent, marginTop: 1 }}>5G 中国移动</div>
            </Box>
          ) : (
            <Box
              style={{
                borderRadius: 7,
                padding: "5px 6px",
                background: preset.cardBg,
                border: `1px solid ${preset.cardBorder}`,
                display: "flex",
                alignItems: "center",
                justifyContent: preset.hero === "right-ring" ? "space-between" : "center",
                gap: 5,
                flexDirection: preset.hero === "right-ring" || preset.hero === "right-ring-div" ? "row" : "row-reverse",
              }}
            >
              <Box style={{ flex: 1, minWidth: 0, textAlign: preset.hero === "right-ring" ? "left" : "center" }}>
                <div style={{ fontSize: 6, color: preset.hero === "right-ring" ? preset.accent : "rgba(255,255,255,0.65)" }}>
                  {preset.hero === "right-ring" ? "5G 中国移动" : "12月25日"}
                </div>
                <div style={{ fontSize: 13, fontWeight: 700, lineHeight: 1.1 }}>07:35</div>
                <div style={{ fontSize: 6, color: preset.hero === "right-ring" ? "rgba(255,255,255,0.65)" : preset.accent }}>
                  {preset.hero === "right-ring" ? "12月25日" : "5G 中国移动"}
                </div>
              </Box>
              {(preset.hero === "right-ring-div" || preset.hero === "left-ring-thick") && (
                <Box style={{ width: 1, height: 24, background: "rgba(255,255,255,0.20)", flexShrink: 0 }} />
              )}
              <Box style={{ width: preset.hero === "right-ring" ? "auto" : "38%", display: "flex", justifyContent: "center", flexShrink: 0 }}>
                <svg width="28" height="28" viewBox="0 0 32 32" style={{ flexShrink: 0 }}>
                  {preset.hero === "right-ring" && (
                    <circle cx="16" cy="16" r="14.5" fill="none" stroke={preset.accent} strokeOpacity="0.45" strokeWidth="1" strokeDasharray="1.3 2.5" />
                  )}
                  <circle cx="16" cy="16" r="11" fill="none" stroke="rgba(255,255,255,0.14)" strokeWidth={preset.hero === "left-ring-thick" ? "3.4" : "2.2"} />
                  <circle
                    cx="16"
                    cy="16"
                    r="11"
                    fill="none"
                    stroke={preset.accent}
                    strokeWidth={preset.hero === "left-ring-thick" ? "3.4" : "2.2"}
                    strokeDasharray="44 69"
                    strokeLinecap="round"
                    transform="rotate(-90 16 16)"
                  />
                  <text x="16" y="18.2" textAnchor="middle" fill="#f2f6fa" fontSize="7" fontWeight="700">62%</text>
                </svg>
              </Box>
            </Box>
          )}

          {/* Sparkline speed card */}
          <Box
            style={{
              borderRadius: 7,
              padding: "4px 6px 3px",
              background: preset.cardBg,
              border: `1px solid ${preset.cardBorder}`,
            }}
          >
            <Box style={{ display: "flex", justifyContent: "space-between", fontSize: 6.5, fontWeight: 700 }}>
              <span style={{ color: preset.accent }}>↓ 23M</span>
              <span style={{ color: preset.accent2 }}>↑ 3.1M</span>
            </Box>
            <svg width="100%" height="16" viewBox="0 0 100 18" preserveAspectRatio="none" style={{ display: "block", marginTop: 2 }}>
              <path d="M0,15 L14,12 L28,13 L42,6 L58,10 L74,7 L88,11 L100,4 L100,18 L0,18 Z" fill={preset.accent} fillOpacity="0.18" />
              <polyline points="0,16 16,15 34,13 52,14 70,12 86,14 100,11" fill="none" stroke={preset.accent2} strokeWidth="1.2" />
              <polyline points="0,15 14,12 28,13 42,6 58,10 74,7 88,11 100,4" fill="none" stroke={preset.accent} strokeWidth="1.6" />
            </svg>
          </Box>

          {/* 2x2 metric tiles */}
          <Box style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 4, flex: 1 }}>
            {preset.tiles.map((tc, idx) => (
              <Box
                key={idx}
                style={{
                  borderRadius: 6,
                  padding: "4px 5px",
                  background: preset.cardBg,
                  border: `1px solid ${preset.cardBorder}`,
                  display: "flex",
                  flexDirection: "column",
                  justifyContent: "space-between",
                }}
              >
                <Box style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                  <Box style={{ width: 16, height: 3, borderRadius: 2, background: "rgba(255,255,255,0.28)" }} />
                  <Box style={{ width: 4, height: 4, borderRadius: "50%", background: tc }} />
                </Box>
                <Box style={{ width: "68%", height: 5, borderRadius: 2, background: "rgba(255,255,255,0.82)" }} />
                <Box style={{ width: "45%", height: 2.5, borderRadius: 2, background: tc, opacity: 0.8 }} />
              </Box>
            ))}
          </Box>
        </>
      )}

      {/* Mini page dots */}
      <Box style={{ display: "flex", justifyContent: "center", gap: 3, paddingTop: 1 }}>
        <Box style={{ width: 10, height: 2.5, borderRadius: 2, background: preset.accent }} />
        <Box style={{ width: 2.5, height: 2.5, borderRadius: "50%", background: "rgba(255,255,255,0.28)" }} />
        <Box style={{ width: 2.5, height: 2.5, borderRadius: "50%", background: "rgba(255,255,255,0.28)" }} />
      </Box>
    </Box>
  );
}

function renderCoverToDataUrl(file) {
  return new Promise((resolve, reject) => {
    const url = URL.createObjectURL(file);
    const img = new Image();
    img.onload = () => {
      try {
        const canvas = document.createElement("canvas");
        canvas.width = SCREEN_W;
        canvas.height = SCREEN_H;
        const ctx = canvas.getContext("2d");
        const scale = Math.max(SCREEN_W / img.width, SCREEN_H / img.height);
        const sw = SCREEN_W / scale;
        const sh = SCREEN_H / scale;
        const sx = (img.width - sw) * 0.5;
        const sy = (img.height - sh) * 0.5;
        ctx.fillStyle = "#070c15";
        ctx.fillRect(0, 0, SCREEN_W, SCREEN_H);
        ctx.drawImage(img, sx, sy, sw, sh, 0, 0, SCREEN_W, SCREEN_H);
        // Prefer PNG for crisp UI wallpaper; fall back to high-quality JPEG if too large.
        let dataUrl = canvas.toDataURL("image/png");
        if (dataUrl.length > 420000) {
          dataUrl = canvas.toDataURL("image/jpeg", 0.9);
        }
        resolve(dataUrl);
      } catch (err) {
        reject(err);
      } finally {
        URL.revokeObjectURL(url);
      }
    };
    img.onerror = () => {
      URL.revokeObjectURL(url);
      reject(new Error("无法读取所选图片，请选择有效的 PNG / JPEG / WebP 图片"));
    };
    img.src = url;
  });
}

function readFileAsBase64(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const res = typeof reader.result === "string" ? reader.result : "";
      const idx = res.indexOf(",");
      resolve(idx >= 0 ? res.slice(idx + 1) : res);
    };
    reader.onerror = () => reject(new Error(`读取文件失败：${file.name}`));
    reader.readAsDataURL(file);
  });
}

function NesRomManager({ api, installed }) {
  const { ask } = useServices();
  const romInputRef = useRef(null);
  const romsRes = useResource(
    () => (installed ? api.control("devui.nes.list", {}) : Promise.resolve(null)),
    [installed],
  );
  const [busy, setBusy] = useState(false);
  const [uploadText, setUploadText] = useState("");
  const [editingFile, setEditingFile] = useState("");
  const [editingName, setEditingName] = useState("");

  const data = romsRes.data;
  const roms = data?.roms ?? [];
  const maxBytes = data?.max_rom_bytes || 4 * 1024 * 1024;

  async function onPickRoms(e) {
    const files = Array.from(e.target.files ?? []);
    e.target.value = "";
    if (!files.length) return;
    setBusy(true);
    let okCount = 0;
    let lastError = "";
    try {
      for (let i = 0; i < files.length; i++) {
        const f = files[i];
        setUploadText(`上传中 (${i + 1}/${files.length})…`);
        if (f.size < 16 || f.size > maxBytes) {
          lastError = `${f.name} 大小超出限制（最大 ${formatBytes(maxBytes)}）`;
          continue;
        }
        try {
          const data_base64 = await readFileAsBase64(f);
          const next = await api.control("devui.nes.upload", {
            filename: f.name,
            data_base64,
            overwrite: true,
          });
          romsRes.setData(next);
          okCount++;
        } catch (err) {
          lastError = `${f.name}: ${err?.message || "上传失败"}`;
        }
      }
      if (okCount > 0 && !lastError) {
        notify(`已上传 ${okCount} 个 NES ROM（在屏幕 ROM 列表点「刷新」即可游玩）`);
      } else if (okCount > 0) {
        notify(`已上传 ${okCount} 个，部分失败：${lastError}`, true);
      } else if (lastError) {
        notify(lastError, true);
      }
    } finally {
      setUploadText("");
      setBusy(false);
    }
  }

  async function submitRename(origFile) {
    const trimmed = editingName.trim();
    if (!trimmed) {
      notify("名称不能为空", true);
      return;
    }
    setBusy(true);
    try {
      const next = await api.control("devui.nes.rename", {
        from: origFile,
        to: trimmed,
      });
      romsRes.setData(next);
      setEditingFile("");
      setEditingName("");
      notify("ROM 及配套存档已重命名");
    } catch (err) {
      notify(err?.message || "重命名失败", true);
    } finally {
      setBusy(false);
    }
  }

  async function confirmDelete(rom) {
    const hasSaves = (rom.save_slots?.length ?? 0) > 0 || rom.has_sram;
    const confirmed = await ask({
      title: "删除 NES ROM",
      confirm: "确认删除",
      confirmColor: "red",
      cancel: "取消",
      body: (
        <Text size="sm">
          确定删除 <strong>{rom.file}</strong>（{formatBytes(rom.bytes)}）
          {hasSaves ? " 以及该游戏的全部即时存档 / 电池存档" : ""}吗？
        </Text>
      ),
    });
    if (!confirmed) return;
    setBusy(true);
    try {
      const next = await api.control("devui.nes.delete", {
        filename: rom.file,
        delete_saves: true,
      });
      romsRes.setData(next);
      notify(`已删除 ${rom.file}`);
    } catch (err) {
      notify(err?.message || "删除失败", true);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Panel
      compact
      title="NES 游戏 ROM 管理"
      icon={Gamepad2}
      right={
        <Group gap="xs" wrap="wrap">
          <Badge size="sm" variant="light" color={roms.length ? "blue" : "gray"}>
            {roms.length} 个 ROM · {formatBytes(data?.total_bytes ?? 0)}
          </Badge>
          <RefreshButton resource={romsRes} disabled={busy || !installed} />
          <Button
            size="xs"
            leftSection={<Upload size={14} />}
            disabled={!installed || busy}
            loading={busy && !!uploadText}
            onClick={() => romInputRef.current?.click()}
          >
            {uploadText || "上传 .nes ROM"}
          </Button>
        </Group>
      }
    >
      <input
        ref={romInputRef}
        type="file"
        accept=".nes,.NES"
        multiple
        style={{ display: "none" }}
        onChange={onPickRoms}
      />
      <Stack gap="xs">
        <Text size="xs" c="dimmed">
          支持批量上传标准 iNES / NES 2.0（.nes，单个最大 {formatBytes(maxBytes)}，共支持 195 种 Mapper）。存放路径：{data?.dir || "/cache/zwrt-devui-u50pro-app/roms"}，上传后在屏幕端「小游戏 → NES 模拟器」点刷新即可游玩。
        </Text>
        <LoadState resource={romsRes}>
          {roms.length === 0 ? (
            <Alert color="gray" p="xs">
              暂无外部 ROM。点击右上角「上传 .nes ROM」批量导入（未上传时，屏幕端也可先运行内置的 2A03 双指测试 ROM）。
            </Alert>
          ) : (
            <Table.ScrollContainer minWidth={420}>
              <Table fz="xs" striped highlightOnHover verticalSpacing={6}>
                <Table.Thead>
                  <Table.Tr>
                    <Table.Th>游戏名称</Table.Th>
                    <Table.Th>规格</Table.Th>
                    <Table.Th>存档</Table.Th>
                    <Table.Th ta="right">大小</Table.Th>
                    <Table.Th ta="right" w={92}>
                      操作
                    </Table.Th>
                  </Table.Tr>
                </Table.Thead>
                <Table.Tbody>
                  {roms.map((rom) => {
                    const isEditing = editingFile === rom.file;
                    const slots = rom.save_slots ?? [];
                    return (
                      <Table.Tr key={rom.file}>
                        <Table.Td>
                          {isEditing ? (
                            <Group gap={4} wrap="nowrap">
                              <TextInput
                                size="xs"
                                value={editingName}
                                disabled={busy}
                                onChange={(e) => setEditingName(e.currentTarget.value)}
                                onKeyDown={(e) => {
                                  if (e.key === "Enter") submitRename(rom.file);
                                  else if (e.key === "Escape") {
                                    setEditingFile("");
                                    setEditingName("");
                                  }
                                }}
                                style={{ minWidth: 140 }}
                              />
                              <ActionIcon
                                size="sm"
                                variant="light"
                                color="teal"
                                disabled={busy}
                                aria-label="保存名称"
                                onClick={() => submitRename(rom.file)}
                              >
                                <Check size={14} />
                              </ActionIcon>
                              <ActionIcon
                                size="sm"
                                variant="subtle"
                                color="gray"
                                disabled={busy}
                                aria-label="取消重命名"
                                onClick={() => {
                                  setEditingFile("");
                                  setEditingName("");
                                }}
                              >
                                <X size={14} />
                              </ActionIcon>
                            </Group>
                          ) : (
                            <Text size="xs" fw={600}>
                              {rom.name}
                            </Text>
                          )}
                        </Table.Td>
                        <Table.Td>
                          <Group gap={4} wrap="wrap">
                            {rom.mapper != null ? (
                              <Badge size="xs" variant="light" color="cyan">
                                Mapper {rom.mapper}
                              </Badge>
                            ) : (
                              <Badge size="xs" variant="light" color="gray">
                                未知头
                              </Badge>
                            )}
                            {rom.prg_kb != null && (
                              <Text size="xs" c="dimmed">
                                {rom.prg_kb}K{rom.chr_kb ? `+${rom.chr_kb}K` : " CHR-RAM"}
                              </Text>
                            )}
                          </Group>
                        </Table.Td>
                        <Table.Td>
                          <Group gap={4} wrap="wrap">
                            {slots.map((s) => (
                              <Badge key={s} size="xs" variant="light" color="teal">
                                槽位 {s}
                              </Badge>
                            ))}
                            {rom.has_sram && (
                              <Badge size="xs" variant="light" color="grape">
                                SRAM
                              </Badge>
                            )}
                            {!slots.length && !rom.has_sram && (
                              <Text size="xs" c="dimmed">
                                —
                              </Text>
                            )}
                          </Group>
                        </Table.Td>
                        <Table.Td ta="right" style={{ fontVariantNumeric: "tabular-nums" }}>
                          {formatBytes(rom.bytes)}
                        </Table.Td>
                        <Table.Td ta="right">
                          <Group gap={4} justify="flex-end" wrap="nowrap">
                            <Tooltip label="重命名">
                              <ActionIcon
                                size="sm"
                                variant="subtle"
                                disabled={busy || isEditing}
                                aria-label={`重命名 ${rom.name}`}
                                onClick={() => {
                                  setEditingFile(rom.file);
                                  setEditingName(rom.name);
                                }}
                              >
                                <Pencil size={14} />
                              </ActionIcon>
                            </Tooltip>
                            <Tooltip label="删除">
                              <ActionIcon
                                size="sm"
                                variant="subtle"
                                color="red"
                                disabled={busy}
                                aria-label={`删除 ${rom.name}`}
                                onClick={() => confirmDelete(rom)}
                              >
                                <Trash2 size={14} />
                              </ActionIcon>
                            </Tooltip>
                          </Group>
                        </Table.Td>
                      </Table.Tr>
                    );
                  })}
                </Table.Tbody>
              </Table>
            </Table.ScrollContainer>
          )}
        </LoadState>
      </Stack>
    </Panel>
  );
}

export function DevuiPage() {
  const api = usePageApi();
  const { connection } = useServices();
  const hasDevui = (connection?.capabilities?.controls ?? []).includes(
    "devui.status",
  );
  const op = useOperation();
  const fileRef = useRef(null);
  const resource = useResource(
    () => (hasDevui ? api.control("devui.status", {}) : Promise.resolve(null)),
    [hasDevui],
  );
  const [previewUrl, setPreviewUrl] = useState("");
  const [savedPreview, setSavedPreview] = useState("");
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewError, setPreviewError] = useState("");
  const [previewRevision, setPreviewRevision] = useState(0);
  const [dim, setDim] = useState(28);
  const [blur, setBlur] = useState(46);
  const [liquidGlass, setLiquidGlass] = useState(true);
  const [themeColor, setThemeColor] = useState("#38d0ff");
  const [surfaceColor, setSurfaceColor] = useState("#161e2c");
  const [homeLayout, setHomeLayout] = useState("classic");
  const [homeTiles, setHomeTiles] = useState([]);
  const [syncPaletteOnLayout, setSyncPaletteOnLayout] = useState(true);
  const [touchedStyle, setTouchedStyle] = useState(false);

  const st = resource.data;
  const installed = !!st?.installed;
  const running = !!st?.running;
  const wp = st?.wallpaper ?? {};
  const themeSupported = typeof wp.liquid_glass === "boolean" && typeof wp.theme_color === "string";
  const surfaceSupported = typeof wp.surface_color === "string";
  const layoutSupported = typeof wp.home_layout === "string";
  const tilesSupported = Array.isArray(wp.home_tiles);
  const effectiveTiles =
    homeTiles.length === 4
      ? homeTiles
      : (LAYOUT_DEFAULT_TILES[homeLayout] ?? LAYOUT_DEFAULT_TILES.amoled);
  const validSurfaceColor = /^#[0-9a-f]{6}$/i.test(surfaceColor);
  const validThemeColor = /^#[0-9a-f]{6}$/i.test(themeColor);
  const canReadWallpaper = (connection?.capabilities?.controls ?? []).includes("devui.wallpaper.get");
  const imagePreview = previewUrl || savedPreview;

  useEffect(() => {
    let active = true;
    setSavedPreview("");
    setPreviewError("");
    setPreviewLoading(false);
    if (!installed || !wp.custom) return;
    if (!canReadWallpaper) {
      setPreviewError("更新 datad 后可预览已保存壁纸");
      return;
    }
    setPreviewLoading(true);
    api.control("devui.wallpaper.get", {}).then(result => {
      if (!active) return;
      if (!result.custom) return;
      if (!["image/png", "image/jpeg"].includes(result.mime) || typeof result.image_base64 !== "string" || !result.image_base64 || result.image_base64.length > 2800000)
        throw new Error("设备返回的壁纸预览无效");
      setSavedPreview(`data:${result.mime};base64,${result.image_base64}`);
    }).catch(error => {
      if (active && error.name !== "AbortError") setPreviewError(error.message || "无法读取壁纸预览");
    }).finally(() => {
      if (active) setPreviewLoading(false);
    });
    return () => { active = false; };
  }, [api, installed, wp.custom, wp.updated_at, wp.bytes, canReadWallpaper, previewRevision]);

  useEffect(() => {
    if (!st || touchedStyle) return;
    if (typeof wp.dim === "number") setDim(wp.dim);
    if (typeof wp.blur === "number") setBlur(wp.blur);
    if (typeof wp.liquid_glass === "boolean") setLiquidGlass(wp.liquid_glass);
    if (typeof wp.theme_color === "string") setThemeColor(wp.theme_color);
    if (typeof wp.surface_color === "string") setSurfaceColor(wp.surface_color);
    if (typeof wp.home_layout === "string") setHomeLayout(wp.home_layout);
    if (Array.isArray(wp.home_tiles)) setHomeTiles(wp.home_tiles);
  }, [st, touchedStyle, wp.dim, wp.blur, wp.liquid_glass, wp.theme_color, wp.surface_color, wp.home_layout, wp.home_tiles]);

  if (!hasDevui) {
    return (
      <Panel title="屏幕 UI（DevUI）" icon={Monitor}>
        <Alert color="gray">
          当前设备机型不支持 U50 Pro 屏幕 UI（DevUI），此功能仅在 ZTE U50 Pro（MU5120）上启用。
        </Alert>
      </Panel>
    );
  }

  async function runAction(action, params, message) {
    return await op.run(
      async () => {
        const next = await api.control(action, params);
        resource.setData(next);
        return next;
      },
      { write: true, message },
    );
  }

  async function onPickFile(e) {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    try {
      const dataUrl = await renderCoverToDataUrl(file);
      setPreviewUrl(dataUrl);
    } catch (err) {
      await op.run(
        async () => {
          throw err;
        },
        { write: false },
      );
    }
  }

  async function applyWallpaper() {
    const payload = { dim, blur };
    if (themeSupported) {
      if (!validThemeColor) return;
      payload.liquid_glass = liquidGlass;
      payload.theme_color = themeColor.toLowerCase();
    }
    if (surfaceSupported) {
      if (!validSurfaceColor) return;
      payload.surface_color = surfaceColor.toLowerCase();
    }
    if (layoutSupported) {
      payload.home_layout = homeLayout;
    }
    if (previewUrl) payload.image_base64 = previewUrl;
    const result = await runAction(
      "devui.wallpaper.set",
      payload,
      previewUrl ? "壁纸已上传并热加载到屏幕" : "屏幕显示效果已更新",
    );
    if (!result) return;
    if (previewUrl) setPreviewRevision(v => v + 1);
    setPreviewUrl("");
    setTouchedStyle(false);
  }

  async function selectHomeLayout(preset) {
    if (!installed || op.busy || !layoutSupported) return;
    setHomeLayout(preset.id);
    const payload = { home_layout: preset.id };
    if (syncPaletteOnLayout) {
      if (themeSupported) {
        payload.theme_color = preset.accent.toLowerCase();
        setThemeColor(preset.accent.toLowerCase());
      }
      if (surfaceSupported) {
        payload.surface_color = preset.surface.toLowerCase();
        setSurfaceColor(preset.surface.toLowerCase());
      }
    }
    const result = await runAction(
      "devui.wallpaper.set",
      payload,
      `主页布局已切换为「${preset.name}」并热加载到屏幕`,
    );
    if (result) setTouchedStyle(false);
  }

  async function saveHomeTiles(nextTiles, message) {
    if (!installed || op.busy || !tilesSupported) return;
    setHomeTiles(nextTiles);
    await runAction("devui.wallpaper.set", { home_tiles: nextTiles }, message);
  }

  function onTileChange(slotIdx, nextId) {
    if (!nextId) return;
    const next = [...effectiveTiles];
    next[slotIdx] = nextId;
    saveHomeTiles(next, "主页 2×2 指标卡片已更新并热加载到屏幕");
  }

  function onTileSwap(slotIdx, delta) {
    const target = slotIdx + delta;
    if (target < 0 || target > 3) return;
    const next = [...effectiveTiles];
    [next[slotIdx], next[target]] = [next[target], next[slotIdx]];
    saveHomeTiles(next, "主页 2×2 卡片顺序已调整");
  }

  async function clearWallpaper() {
    const result = await runAction("devui.wallpaper.set", { clear: true }, "已恢复默认渐变壁纸");
    if (!result) return;
    setPreviewUrl("");
    setSavedPreview("");
    setTouchedStyle(false);
  }

  return (
    <Stack>
      <LoadState resource={resource}>
        <Panel
          title="屏幕 UI（DevUI）运行控制"
          icon={Monitor}
          right={
            <Group gap="xs">
              <Badge
                variant="light"
                color={!installed ? "gray" : running ? "teal" : "orange"}
              >
                {!installed ? "未安装" : running ? "运行中" : "已停止"}
              </Badge>
              <RefreshButton resource={resource} disabled={op.busy} />
            </Group>
          }
        >
          <Stack>
            {!installed && (
              <Alert color="orange">
                未在 {st?.dir || "/cache/zwrt-devui-u50pro-app"} 检测到
                zwrt-devui-u50pro。使用带 DevUI 的 deploy_kano 安装包即可一键部署。
              </Alert>
            )}
            <InfoGrid
              items={[
                ["安装目录", st?.dir],
                ["进程 PID", running ? String(st?.pid ?? "—") : "未运行"],
                ["程序大小", installed ? formatBytes(st?.binary_bytes) : "—"],
                [
                  "字体资源",
                  installed
                    ? st?.assets?.font
                      ? "中文字体已就绪"
                      : "系统默认字体"
                    : "—",
                ],
                [
                  "二进制校验",
                  st?.binary_sha256 ? `${st.binary_sha256.slice(0, 16)}…` : "—",
                ],
              ]}
            />
            <Group>
              <Button
                leftSection={<Play size={15} />}
                disabled={!installed || running || op.busy}
                loading={op.busy}
                onClick={() => runAction("devui.start", {}, "屏幕 UI 已启动")}
              >
                启动屏幕 UI
              </Button>
              <Button
                variant="light"
                color="orange"
                leftSection={<Square size={15} />}
                disabled={!installed || !running || op.busy}
                loading={op.busy}
                onClick={() =>
                  runAction("devui.stop", {}, "屏幕 UI 已停止并恢复原厂屏幕")
                }
              >
                停止（回原厂屏）
              </Button>
              <Button
                variant="light"
                leftSection={<RotateCcw size={15} />}
                disabled={!installed || op.busy}
                loading={op.busy}
                onClick={() => runAction("devui.restart", {}, "屏幕 UI 已重启")}
              >
                重启
              </Button>
            </Group>
            <Switch
              label="跟随 datad 开机自启"
              description="开启后，每次 zwrt-datad 启动时自动后台拉起屏幕 UI；异常退出不影响 datad 主服务与网页控制台。"
              checked={!!st?.autostart}
              disabled={!installed || op.busy}
              onChange={(e) =>
                runAction(
                  "devui.autostart.set",
                  { enabled: e.currentTarget.checked },
                  e.currentTarget.checked ? "已开启屏幕 UI 自启" : "已关闭屏幕 UI 自启",
                )
              }
            />
          </Stack>
        </Panel>

        <Panel
          title="主页主题布局"
          icon={LayoutGrid}
          right={
            <Badge variant="light" color="cyan">
              当前：{HOME_LAYOUT_PRESETS.find((p) => p.id === homeLayout)?.name || "经典表盘"}
            </Badge>
          }
        >
          <Stack gap="sm">
            <Group justify="space-between" align="center" wrap="wrap" gap="xs">
              <Text size="sm" c="dimmed">
                点击任意主题卡片即可实时热切换到设备主页（含实时网速波形、2×2 指标卡与电量环，且与自定义壁纸完全兼容）。
              </Text>
              <Switch
                size="xs"
                label="切换时同步全局配色"
                checked={syncPaletteOnLayout}
                disabled={!installed || op.busy || !layoutSupported}
                onChange={(e) => setSyncPaletteOnLayout(e.currentTarget.checked)}
              />
            </Group>
            {installed && !layoutSupported && (
              <Text size="xs" c="dimmed">更新 datad 后可切换屏幕主页主题布局</Text>
            )}
            <Box
              style={{
                display: "grid",
                gridTemplateColumns: "repeat(auto-fill, minmax(128px, 1fr))",
                gap: 10,
              }}
            >
              {HOME_LAYOUT_PRESETS.map((preset) => {
                const active = homeLayout === preset.id;
                return (
                  <Box
                    key={preset.id}
                    component="button"
                    type="button"
                    disabled={!installed || op.busy || !layoutSupported}
                    onClick={() => selectHomeLayout(preset)}
                    style={{
                      appearance: "none",
                      background: "var(--control-bg)",
                      border: active
                        ? `2px solid ${preset.accent}`
                        : "1px solid var(--mantine-color-default-border)",
                      borderRadius: 12,
                      padding: 8,
                      textAlign: "left",
                      cursor: !installed || op.busy || !layoutSupported ? "not-allowed" : "pointer",
                      opacity: !installed || !layoutSupported ? 0.55 : 1,
                      boxShadow: active ? `0 0 0 2px ${preset.accent}33` : "none",
                      transition: "border-color 140ms ease, transform 120ms ease",
                    }}
                  >
                    <HomeLayoutMockup preset={preset} />
                    <Group justify="space-between" align="center" mt={6} gap={4} wrap="nowrap">
                      <Text size="xs" fw={700} truncate>
                        {preset.name}
                      </Text>
                      {active && (
                        <Badge size="xs" variant="filled" color="teal" px={5} leftSection={<Check size={10} />}>
                          使用中
                        </Badge>
                      )}
                    </Group>
                    <Text size="10px" c="dimmed" mt={2} lineClamp={2} style={{ lineHeight: 1.35 }}>
                      {preset.desc}
                    </Text>
                  </Box>
                );
              })}
            </Box>

            {homeLayout !== "classic" && (
              <>
                <Divider my={4} />
                <Stack gap="xs">
                  <Group justify="space-between" align="center" wrap="wrap" gap="xs">
                    <Box>
                      <Group gap="xs" align="center">
                        <Text size="sm" fw={700}>
                          底部 2×2 指标卡片自定义
                        </Text>
                        <Badge size="xs" variant="light" color={homeTiles.length === 4 ? "cyan" : "gray"}>
                          {homeTiles.length === 4 ? "自定义" : "主题默认"}
                        </Badge>
                      </Group>
                      <Text size="xs" c="dimmed">
                        自由选择 4 个卡片的显示内容与顺序，屏幕端全部支持点击跳转到对应页面。
                      </Text>
                    </Box>
                    <Button
                      size="compact-xs"
                      variant="light"
                      leftSection={<RotateCcw size={12} />}
                      disabled={!installed || op.busy || !tilesSupported || homeTiles.length === 0}
                      onClick={() => saveHomeTiles([], "已恢复当前主题默认卡片配置")}
                    >
                      恢复主题默认
                    </Button>
                  </Group>
                  {installed && !tilesSupported && (
                    <Text size="xs" c="dimmed">更新 datad 后可自定义底部 2×2 指标卡片</Text>
                  )}
                  <Box
                    style={{
                      display: "grid",
                      gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))",
                      gap: 10,
                    }}
                  >
                    {[0, 1, 2, 3].map((slotIdx) => (
                      <Box
                        key={slotIdx}
                        style={{
                          borderRadius: 10,
                          padding: "8px 10px",
                          background: "var(--control-bg)",
                          border: "1px solid var(--mantine-color-default-border)",
                        }}
                      >
                        <Group justify="space-between" align="center" mb={6} gap={4}>
                          <Text size="xs" fw={700} c="dimmed">
                            {SLOT_POSITIONS[slotIdx]}
                          </Text>
                          <Group gap={4}>
                            <Tooltip label="前移一位">
                              <ActionIcon
                                size="xs"
                                variant="subtle"
                                disabled={!installed || op.busy || !tilesSupported || slotIdx === 0}
                                onClick={() => onTileSwap(slotIdx, -1)}
                                aria-label={`前移 ${SLOT_POSITIONS[slotIdx]}`}
                              >
                                <ArrowLeft size={13} />
                              </ActionIcon>
                            </Tooltip>
                            <Tooltip label="后移一位">
                              <ActionIcon
                                size="xs"
                                variant="subtle"
                                disabled={!installed || op.busy || !tilesSupported || slotIdx === 3}
                                onClick={() => onTileSwap(slotIdx, 1)}
                                aria-label={`后移 ${SLOT_POSITIONS[slotIdx]}`}
                              >
                                <ArrowRight size={13} />
                              </ActionIcon>
                            </Tooltip>
                          </Group>
                        </Group>
                        <Select
                          size="xs"
                          allowDeselect={false}
                          data={HOME_TILE_OPTIONS}
                          value={effectiveTiles[slotIdx]}
                          disabled={!installed || op.busy || !tilesSupported}
                          onChange={(val) => onTileChange(slotIdx, val)}
                        />
                      </Box>
                    ))}
                  </Box>
                </Stack>
              </>
            )}
          </Stack>
        </Panel>

        <Panel
          title="自定义壁纸与液态玻璃"
          icon={ImageIcon}
          right={
            <Badge variant="light" color={wp.custom ? "cyan" : "gray"}>
              {wp.custom
                ? `自定义 (${String(wp.format || "img").toUpperCase()} · ${formatBytes(wp.bytes)})`
                : "默认渐变"}
            </Badge>
          }
        >
          <Stack>
            <Text size="sm" c="dimmed">
              选择任意图片后会自动居中裁切为 240×320，并即时应用到设备屏幕与卡片背景。
            </Text>
            <input
              ref={fileRef}
              type="file"
              accept="image/png,image/jpeg,image/webp"
              style={{ display: "none" }}
              onChange={onPickFile}
            />
            <Group align="flex-start" wrap="wrap">
              <Box
                data-testid="devui-wallpaper-preview"
                style={{
                  width: 120,
                  height: 160,
                  borderRadius: 12,
                  overflow: "hidden",
                  border: "1px solid var(--mantine-color-default-border)",
                  background: wp.custom || imagePreview ? "var(--control-bg)" : "radial-gradient(circle at 50% 38%, #19344c 0%, #0c1626 52%, #070c15 80%)",
                  position: "relative",
                  flexShrink: 0,
                }}
              >
                {imagePreview && <img src={imagePreview} alt="DevUI 壁纸预览" style={{width:"100%",height:"100%",objectFit:"cover",display:"block"}} onError={() => setPreviewError("壁纸预览解码失败")}/>}
                <Box
                  style={{
                    position: "absolute",
                    inset: 0,
                    background: `rgba(0,0,0,${(dim / 100).toFixed(2)})`,
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    padding: 8,
                  }}
                >
                  <Box
                    style={{
                      width: "86%",
                      padding: "8px 6px",
                      borderRadius: 10,
                      background: validSurfaceColor ? `${surfaceColor}80` : "rgba(22,30,44,0.5)",
                      backdropFilter: liquidGlass ? `blur(${Math.round((blur / 100) * 10)}px)` : "none",
                      textAlign: "center",
                    }}
                  >
                    <Text size="xs" fw={700} c="white">
                      {!previewUrl && previewLoading ? <Loader size="xs" color="white" aria-label="正在读取壁纸预览"/> : previewUrl ? "240×320 预览" : imagePreview ? "当前自定义" : wp.custom ? "预览暂不可用" : "默认壁纸"}
                    </Text>
                  </Box>
                </Box>
              </Box>
              <Stack style={{ flex: 1, minWidth: 210 }} gap="sm">
                <Switch aria-label="液态玻璃效果" label="液态玻璃效果" description="关闭后保留透明卡片，取消折射与模糊" checked={liquidGlass} disabled={!installed || op.busy || !themeSupported} onChange={event => {setLiquidGlass(event.currentTarget.checked);setTouchedStyle(true);}}/>
                <ColorInput aria-label="全局主题色" label="全局主题色" description="所有卡片、弹窗与提示的底色" format="hex" value={surfaceColor} onChange={value => {setSurfaceColor(value);setTouchedStyle(true);}} disabled={!installed || op.busy || !surfaceSupported} error={validSurfaceColor ? undefined : "请输入 #RRGGBB 颜色"} swatches={["#161e2c","#243b53","#1f3430","#37283f","#403129","#222222"]}/>
                <ColorInput aria-label="强调色" label="强调色" description="按钮、选中项与图标" format="hex" value={themeColor} onChange={value => {setThemeColor(value);setTouchedStyle(true);}} disabled={!installed || op.busy || !themeSupported} error={validThemeColor ? undefined : "请输入 #RRGGBB 颜色"} swatches={["#38d0ff","#60a5fa","#a78bfa","#f472b6","#fb923c","#fbbf24","#2dd4bf","#a3e635"]}/>
                {installed && !themeSupported && <Text size="xs" c="dimmed">更新 datad 后可设置屏幕玻璃效果和主题色</Text>}
                {!previewUrl && previewError && <Group gap="xs"><Text size="xs" c="dimmed">{previewError}</Text>{canReadWallpaper && <Button size="compact-xs" variant="subtle" onClick={() => setPreviewRevision(v => v + 1)}>重试预览</Button>}</Group>}
                <Box>
                  <Group justify="space-between" mb={4}>
                    <Text size="xs" fw={600}>
                      壁纸压暗（保护文字对比度）
                    </Text>
                    <Text size="xs" c="dimmed">
                      {dim}%
                    </Text>
                  </Group>
                  <Slider
                    aria-label="壁纸压暗"
                    thumbLabel="壁纸压暗"
                    min={0}
                    max={85}
                    value={dim}
                    disabled={!installed || op.busy}
                    onChange={(v) => {
                      setDim(v);
                      setTouchedStyle(true);
                    }}
                  />
                </Box>
                <Box>
                  <Group justify="space-between" mb={4}>
                    <Text size="xs" fw={600}>
                      液态玻璃模糊度
                    </Text>
                    <Text size="xs" c="dimmed">
                      {blur}%
                    </Text>
                  </Group>
                  <Slider
                    aria-label="液态玻璃模糊度"
                    thumbLabel="液态玻璃模糊度"
                    min={0}
                    max={100}
                    value={blur}
                    disabled={!installed || op.busy || !liquidGlass}
                    onChange={(v) => {
                      setBlur(v);
                      setTouchedStyle(true);
                    }}
                  />
                </Box>
                <Group>
                  <Button
                    variant="light"
                    leftSection={<Upload size={15} />}
                    disabled={!installed || op.busy}
                    onClick={() => fileRef.current?.click()}
                  >
                    选择图片
                  </Button>
                  <Button
                    disabled={!installed || (!previewUrl && !wp.custom && !touchedStyle) || op.busy || (themeSupported && !validThemeColor) || (surfaceSupported && !validSurfaceColor)}
                    loading={op.busy}
                    onClick={applyWallpaper}
                  >
                    {previewUrl ? "上传并生效" : "保存效果参数"}
                  </Button>
                  <Button
                    variant="light"
                    color="red"
                    leftSection={<Trash2 size={15} />}
                    disabled={!installed || op.busy}
                    loading={op.busy}
                    onClick={clearWallpaper}
                  >
                    恢复默认
                  </Button>
                </Group>
              </Stack>
            </Group>
          </Stack>
        </Panel>

        <NesRomManager api={api} installed={installed} />
      </LoadState>
    </Stack>
  );
}
