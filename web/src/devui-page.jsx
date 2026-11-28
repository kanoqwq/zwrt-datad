import React, { useEffect, useRef, useState } from "react";
import {
  Alert,
  Badge,
  Box,
  Button,
  Group,
  Slider,
  Stack,
  Switch,
  Text,
} from "@mantine/core";
import {
  Image as ImageIcon,
  Monitor,
  Play,
  RotateCcw,
  Square,
  Trash2,
  Upload,
} from "lucide-react";
import { formatBytes } from "../core.js";
import { useOperation, usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { InfoGrid, Panel, useServices } from "./ui.jsx";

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
  const [dim, setDim] = useState(28);
  const [blur, setBlur] = useState(46);
  const [touchedStyle, setTouchedStyle] = useState(false);

  const st = resource.data;
  const installed = !!st?.installed;
  const running = !!st?.running;
  const wp = st?.wallpaper ?? {};

  useEffect(() => {
    if (!st || touchedStyle) return;
    if (typeof wp.dim === "number") setDim(wp.dim);
    if (typeof wp.blur === "number") setBlur(wp.blur);
  }, [st, touchedStyle, wp.dim, wp.blur]);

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
    await op.run(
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
    if (previewUrl) payload.image_base64 = previewUrl;
    await runAction(
      "devui.wallpaper.set",
      payload,
      previewUrl ? "壁纸已上传并热加载到屏幕" : "壁纸压暗与模糊参数已更新",
    );
    setPreviewUrl("");
    setTouchedStyle(false);
  }

  async function clearWallpaper() {
    await runAction("devui.wallpaper.set", { clear: true }, "已恢复默认渐变壁纸");
    setPreviewUrl("");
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
                style={{
                  width: 120,
                  height: 160,
                  borderRadius: 12,
                  overflow: "hidden",
                  border: "1px solid var(--mantine-color-default-border)",
                  background: previewUrl
                    ? `url(${previewUrl}) center/cover no-repeat`
                    : "radial-gradient(circle at 50% 38%, #19344c 0%, #0c1626 52%, #070c15 80%)",
                  position: "relative",
                  flexShrink: 0,
                }}
              >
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
                      background: "rgba(22,30,44,0.45)",
                      backdropFilter: `blur(${Math.round((blur / 100) * 10)}px)`,
                      textAlign: "center",
                    }}
                  >
                    <Text size="xs" fw={700} c="white">
                      {previewUrl ? "240×320 预览" : wp.custom ? "当前自定义" : "默认壁纸"}
                    </Text>
                  </Box>
                </Box>
              </Box>
              <Stack style={{ flex: 1, minWidth: 210 }} gap="sm">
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
                    min={0}
                    max={100}
                    value={blur}
                    disabled={!installed || op.busy}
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
                    disabled={!installed || (!previewUrl && !wp.custom) || op.busy}
                    loading={op.busy}
                    onClick={applyWallpaper}
                  >
                    {previewUrl ? "上传并生效" : "保存效果参数"}
                  </Button>
                  <Button
                    variant="light"
                    color="red"
                    leftSection={<Trash2 size={15} />}
                    disabled={!installed || (!wp.custom && !previewUrl) || op.busy}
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
      </LoadState>
    </Stack>
  );
}
