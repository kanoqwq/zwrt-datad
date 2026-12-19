import React, { useEffect, useRef, useState } from "react";
import {
  ActionIcon,
  Alert,
  Badge,
  Box,
  Button,
  ColorInput,
  Group,
  Loader,
  Slider,
  Stack,
  Switch,
  Table,
  Text,
  TextInput,
  Tooltip,
} from "@mantine/core";
import {
  Check,
  Gamepad2,
  Image as ImageIcon,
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
  const [touchedStyle, setTouchedStyle] = useState(false);

  const st = resource.data;
  const installed = !!st?.installed;
  const running = !!st?.running;
  const wp = st?.wallpaper ?? {};
  const themeSupported = typeof wp.liquid_glass === "boolean" && typeof wp.theme_color === "string";
  const surfaceSupported = typeof wp.surface_color === "string";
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
  }, [st, touchedStyle, wp.dim, wp.blur, wp.liquid_glass, wp.theme_color, wp.surface_color]);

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
              选择任意图片后会在浏览器内自动居中裁切为 240×320，并热加载到真机屏幕与液态玻璃卡片背景（无需重启屏幕 UI）。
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
