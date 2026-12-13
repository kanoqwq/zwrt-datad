import React, { useEffect, useRef, useState } from "react";
import {
  ActionIcon,
  Alert,
  Badge,
  Button,
  Code,
  Group,
  Modal,
  NumberInput,
  Progress,
  SegmentedControl,
  Select,
  SimpleGrid,
  Stack,
  Tabs,
  Text,
  Textarea,
  TextInput,
} from "@mantine/core";
import {
  Download,
  Gauge,
  Globe,
  Play,
  Plus,
  Settings2,
  Square,
  Trash2,
  Upload,
  Wifi,
} from "lucide-react";
import { formatBytes } from "../core.js";
import { useOperation, usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { Panel, useServices } from "./ui.jsx";

function formatRate(bytesPerSec, unit) {
  const v = Number(bytesPerSec) || 0;
  if (unit === "mbs") {
    return `${(v / (1024 * 1024)).toFixed(2)} MB/s`;
  }
  return `${((v * 8) / 1_000_000).toFixed(2)} Mbps`;
}

function SpeedChart({ samples, unit }) {
  const list = Array.isArray(samples) ? samples : [];
  if (list.length < 2) {
    return (
      <Text size="xs" c="dimmed" ta="center" py="md">
        等待采样数据…
      </Text>
    );
  }
  const factor = unit === "mbs" ? 1 / (1024 * 1024) : 8 / 1_000_000;
  const maxVal = Math.max(
    1,
    ...list.map((s) => Math.max(s.download_bps || 0, s.upload_bps || 0) * factor),
  );
  const w = 600;
  const h = 150;
  const padX = 8;
  const padY = 12;
  const plotW = w - padX * 2;
  const plotH = h - padY * 2;
  const toPoints = (key) =>
    list
      .map((s, idx) => {
        const x = padX + (idx / Math.max(1, list.length - 1)) * plotW;
        const y =
          padY + plotH - (((s[key] || 0) * factor) / maxVal) * plotH;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(" ");
  const hasUp = list.some((s) => (s.upload_bps || 0) > 0);
  const hasDown = list.some((s) => (s.download_bps || 0) > 0);
  return (
    <div style={{ width: "100%", overflow: "hidden" }}>
      <svg
        viewBox={`0 0 ${w} ${h}`}
        style={{ width: "100%", height: 150, display: "block" }}
      >
        {[0.25, 0.5, 0.75, 1].map((frac) => {
          const y = padY + plotH * (1 - frac);
          return (
            <line
              key={frac}
              x1={padX}
              x2={w - padX}
              y1={y}
              y2={y}
              stroke="currentColor"
              strokeOpacity="0.12"
              strokeDasharray="4 4"
            />
          );
        })}
        {hasDown && (
          <polyline
            fill="none"
            stroke="var(--mantine-color-blue-5)"
            strokeWidth="2.5"
            strokeLinejoin="round"
            strokeLinecap="round"
            points={toPoints("download_bps")}
          />
        )}
        {hasUp && (
          <polyline
            fill="none"
            stroke="var(--mantine-color-teal-5)"
            strokeWidth="2.5"
            strokeLinejoin="round"
            strokeLinecap="round"
            points={toPoints("upload_bps")}
          />
        )}
      </svg>
      <Group justify="space-between" px={4}>
        <Text size="xs" c="dimmed">
          峰值刻度 {maxVal.toFixed(1)} {unit === "mbs" ? "MB/s" : "Mbps"}
        </Text>
        <Group gap="sm">
          {hasDown && (
            <Text size="xs" c="blue">
              ● 下载
            </Text>
          )}
          {hasUp && (
            <Text size="xs" c="teal">
              ● 上传
            </Text>
          )}
        </Group>
      </Group>
    </div>
  );
}

function ProfileManagerModal({ opened, onClose, config, onSave, busy }) {
  const { notify } = useServices();
  const [profiles, setProfiles] = useState([]);
  const [selectedId, setSelectedId] = useState(1);
  const [importText, setImportText] = useState("");
  const [showImport, setShowImport] = useState(false);
  const fileRef = useRef(null);

  useEffect(() => {
    if (opened) {
      const list = Array.isArray(config?.profiles) ? config.profiles : [];
      setProfiles(
        list.map((p) => ({
          id: p.id,
          name: p.name || `配置 ${p.id}`,
          downloadText: (
            p.downloadEndpoints?.map((e) => e.url) ??
            p.downloadUrls ??
            []
          ).join("\n"),
          uploadText: (
            p.uploadEndpoints?.map((e) => e.url) ??
            p.uploadUrls ??
            []
          ).join("\n"),
          rawDown: p.downloadEndpoints ?? [],
          rawUp: p.uploadEndpoints ?? [],
        })),
      );
      setSelectedId(config?.selectedProfileId || list[0]?.id || 1);
      setShowImport(false);
      setImportText("");
    }
  }, [opened, config]);

  function addProfile() {
    const nextId =
      profiles.reduce((m, p) => Math.max(m, Number(p.id) || 0), 0) + 1;
    setProfiles((prev) => [
      ...prev,
      {
        id: nextId,
        name: `测速配置 ${nextId}`,
        downloadText: "",
        uploadText: "",
        rawDown: [],
        rawUp: [],
      },
    ]);
    setSelectedId(nextId);
  }

  function removeProfile(id) {
    setProfiles((prev) => prev.filter((p) => p.id !== id));
  }

  function updateProfile(id, patch) {
    setProfiles((prev) =>
      prev.map((p) => (p.id === id ? { ...p, ...patch } : p)),
    );
  }

  async function handleImportJson(raw) {
    try {
      const parsed = JSON.parse(raw);
      if (!Array.isArray(parsed.profiles) || parsed.profiles.length === 0) {
        notify("JSON 中没有有效的 profiles 列表", true);
        return;
      }
      await onSave(parsed);
      setShowImport(false);
      setImportText("");
      onClose();
    } catch (e) {
      notify(`解析 JSON 失败：${e.message || e}`, true);
    }
  }

  function handleExport() {
    const json = JSON.stringify(
      {
        format: "SPEED_TEST_CONFIG",
        version: 2,
        selectedProfileId: config?.selectedProfileId || 1,
        profiles: config?.profiles || [],
      },
      null,
      2,
    );
    const blob = new Blob([json], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = "speed-profiles.json";
    a.click();
    URL.revokeObjectURL(url);
  }

  async function saveEdited() {
    const built = profiles
      .map((p) => {
        const downLines = p.downloadText
          .split(/\r?\n/)
          .map((s) => s.trim())
          .filter(Boolean);
        const upLines = p.uploadText
          .split(/\r?\n/)
          .map((s) => s.trim())
          .filter(Boolean);
        const mapEps = (lines, prevRaw) =>
          lines.map((url) => {
            const existing = prevRaw.find((e) => e.url === url);
            return existing || { url, method: "", headers: {} };
          });
        return {
          id: p.id,
          name: p.name.trim() || `配置 ${p.id}`,
          downloadUrls: downLines,
          uploadUrls: upLines,
          downloadEndpoints: mapEps(downLines, p.rawDown),
          uploadEndpoints: mapEps(upLines, p.rawUp),
        };
      })
      .filter(
        (p) =>
          p.downloadEndpoints.length > 0 || p.uploadEndpoints.length > 0,
      );
    await onSave({
      format: "SPEED_TEST_CONFIG",
      version: 2,
      selectedProfileId: selectedId,
      profiles: built,
    });
    onClose();
  }

  return (
    <Modal
      opened={opened}
      onClose={onClose}
      title="「跑满了吗」测速配置管理"
      size="lg"
    >
      <Stack>
        <Text size="xs" c="dimmed">
          完全兼容「跑满了吗」v2 测速配置文件（<Code>SPEED_TEST_CONFIG</Code>
          ），配置直接保存在路由器本机，不依赖浏览器缓存。
        </Text>
        <Group gap="xs" wrap="wrap">
          <Button
            size="xs"
            variant="light"
            leftSection={<Plus size={14} />}
            onClick={addProfile}
          >
            新增配置
          </Button>
          <Button
            size="xs"
            variant="default"
            leftSection={<Upload size={14} />}
            onClick={() => fileRef.current?.click()}
          >
            导入 JSON 文件
          </Button>
          <input
            ref={fileRef}
            type="file"
            accept=".json,application/json"
            style={{ display: "none" }}
            onChange={(e) => {
              const f = e.target.files?.[0];
              if (!f) return;
              f.text().then((txt) => void handleImportJson(txt));
              e.target.value = "";
            }}
          />
          <Button
            size="xs"
            variant="default"
            onClick={() => setShowImport((v) => !v)}
          >
            {showImport ? "收起粘贴导入" : "粘贴 JSON 导入"}
          </Button>
          <Button
            size="xs"
            variant="default"
            leftSection={<Download size={14} />}
            disabled={!config?.profiles?.length}
            onClick={handleExport}
          >
            导出 JSON
          </Button>
        </Group>

        {showImport && (
          <Stack gap="xs">
            <Textarea
              label="粘贴「跑满了吗」JSON 配置"
              minRows={5}
              autosize
              maxRows={10}
              value={importText}
              onChange={(e) => setImportText(e.currentTarget.value)}
              placeholder='{"format":"SPEED_TEST_CONFIG","version":2,"selectedProfileId":1,"profiles":[...]}'
            />
            <Group justify="flex-end">
              <Button
                size="xs"
                loading={busy}
                onClick={() => void handleImportJson(importText)}
              >
                导入并保存
              </Button>
            </Group>
          </Stack>
        )}

        {profiles.length === 0 ? (
          <Alert color="gray" variant="light">
            暂无测速配置，请点击「新增配置」或导入「跑满了吗」JSON 文件。
          </Alert>
        ) : (
          <Stack gap="sm">
            {profiles.map((p) => (
              <Panel
                key={p.id}
                title={`#${p.id} ${p.name}`}
                right={
                  <Group gap={6}>
                    <Button
                      size="compact-xs"
                      variant={selectedId === p.id ? "filled" : "light"}
                      onClick={() => setSelectedId(p.id)}
                    >
                      {selectedId === p.id ? "当前选中" : "设为默认"}
                    </Button>
                    <ActionIcon
                      size="sm"
                      variant="subtle"
                      color="red"
                      aria-label="删除配置"
                      onClick={() => removeProfile(p.id)}
                    >
                      <Trash2 size={14} />
                    </ActionIcon>
                  </Group>
                }
              >
                <Stack gap="xs">
                  <TextInput
                    label="配置名称"
                    size="xs"
                    value={p.name}
                    onChange={(e) =>
                      updateProfile(p.id, { name: e.currentTarget.value })
                    }
                  />
                  <Textarea
                    label="下载测速 URL（每行一个 http(s):// 地址）"
                    size="xs"
                    minRows={2}
                    autosize
                    maxRows={6}
                    value={p.downloadText}
                    onChange={(e) =>
                      updateProfile(p.id, {
                        downloadText: e.currentTarget.value,
                      })
                    }
                    placeholder="https://example.com/100mb.bin"
                  />
                  <Textarea
                    label="上传测速 URL（每行一个，可留空）"
                    size="xs"
                    minRows={2}
                    autosize
                    maxRows={6}
                    value={p.uploadText}
                    onChange={(e) =>
                      updateProfile(p.id, { uploadText: e.currentTarget.value })
                    }
                    placeholder="https://example.com/upload"
                  />
                </Stack>
              </Panel>
            ))}
          </Stack>
        )}

        <Group justify="flex-end">
          <Button variant="default" onClick={onClose}>
            取消
          </Button>
          <Button loading={busy} onClick={() => void saveEdited()}>
            保存到设备
          </Button>
        </Group>
      </Stack>
    </Modal>
  );
}

export function SpeedtestPage() {
  const api = usePageApi();
  const { notify } = useServices();
  const op = useOperation();
  const [tab, setTab] = useState("full");

  // --- Tab 1: 跑满了吗 (device-origin multi-stream) ---
  const fullRes = useResource(() => api.request("/full-speed"), []);
  const [mode, setMode] = useState("download");
  const [duration, setDuration] = useState("30000");
  const [unit, setUnit] = useState("mbps");
  const [selectedProfileId, setSelectedProfileId] = useState("");
  const [profileModal, setProfileModal] = useState(false);

  // --- Tab 2: LAN speedtest ---
  const [lanChunks, setLanChunks] = useState("16");
  const [lanState, setLanState] = useState({
    running: false,
    finished: false,
    cancelled: false,
    bytes: 0,
    total: 0,
    elapsedMs: 0,
    currentMbps: 0,
    avgMbps: 0,
    error: "",
  });
  const lanAbortRef = useRef(null);

  // --- Tab 3: WAN single URL + Cloudflare ---
  const [wanUrl, setWanUrl] = useState("");
  const [wanDuration, setWanDuration] = useState("30000");
  const [cfBytesMb, setCfBytesMb] = useState(25);
  const [cfThreads, setCfThreads] = useState(4);
  const [cfRuns, setCfRuns] = useState("1");
  const cfStateRes = useResource(() => api.request("/state"), []);

  const config = fullRes.data?.config;
  const run = fullRes.data?.run;
  const profiles = config?.profiles ?? [];

  useEffect(() => {
    if (!selectedProfileId && config?.selectedProfileId) {
      setSelectedProfileId(String(config.selectedProfileId));
    } else if (
      selectedProfileId &&
      profiles.length > 0 &&
      !profiles.some((p) => String(p.id) === selectedProfileId)
    ) {
      setSelectedProfileId(String(profiles[0].id));
    }
  }, [config?.selectedProfileId, profiles.length]);

  // Poll /full-speed at 400ms while a device-origin test is running
  useEffect(() => {
    if (!run?.running) return undefined;
    const timer = setInterval(() => {
      api
        .request("/full-speed")
        .then((d) => fullRes.setData(d))
        .catch(() => {});
    }, 400);
    return () => clearInterval(timer);
  }, [run?.running]);

  // Poll /state while Cloudflare speedtest is running
  const cf = cfStateRes.data?.speedtest;
  useEffect(() => {
    if (cf?.state !== "running") return undefined;
    const timer = setInterval(() => {
      api
        .request("/state")
        .then((d) => cfStateRes.setData(d))
        .catch(() => {});
    }, 600);
    return () => clearInterval(timer);
  }, [cf?.state]);

  // Cleanup LAN abort on unmount
  useEffect(() => {
    return () => lanAbortRef.current?.abort();
  }, []);

  async function saveProfiles(nextCfg) {
    await op.run(
      async () => {
        const res = await api.request("/full-speed/profiles", {
          method: "POST",
          body: nextCfg,
        });
        fullRes.setData(res);
      },
      { write: true, message: "测速配置已保存到设备" },
    );
  }

  async function startFullSpeed() {
    const pid = Number(selectedProfileId || config?.selectedProfileId || 0);
    if (!pid) {
      notify("请先在「配置管理」中导入或添加测速配置", true);
      setProfileModal(true);
      return;
    }
    const unlimited = duration === "unlimited";
    await op.run(
      async () => {
        const res = await api.request("/full-speed/start", {
          method: "POST",
          body: {
            profile_id: pid,
            mode,
            duration_ms: unlimited ? 0 : Number(duration),
            unlimited,
          },
        });
        fullRes.setData(res);
      },
      { write: true, message: "测速已启动" },
    );
  }

  async function startSingleWan() {
    const target = wanUrl.trim();
    if (!target.startsWith("http://") && !target.startsWith("https://")) {
      notify("请输入以 http:// 或 https:// 开头的测速文件地址", true);
      return;
    }
    const unlimited = wanDuration === "unlimited";
    await op.run(
      async () => {
        const res = await api.request("/full-speed/start", {
          method: "POST",
          body: {
            single_url: target,
            mode: "download",
            duration_ms: unlimited ? 0 : Number(wanDuration),
            unlimited,
          },
        });
        fullRes.setData(res);
      },
      { write: true, message: "外网单点测速已启动" },
    );
  }

  async function stopFullSpeed() {
    await op.run(
      async () => {
        const res = await api.request("/full-speed/stop", {
          method: "POST",
          body: {},
        });
        fullRes.setData(res);
      },
      { write: true, message: "已停止测速" },
    );
  }

  async function startLanSpeedtest() {
    lanAbortRef.current?.abort();
    const ctrl = new AbortController();
    lanAbortRef.current = ctrl;
    const chunks = Number(lanChunks) || 16;
    const expectedTotal = chunks * 8 * 1024 * 1024;
    setLanState({
      running: true,
      finished: false,
      cancelled: false,
      bytes: 0,
      total: expectedTotal,
      elapsedMs: 0,
      currentMbps: 0,
      avgMbps: 0,
      error: "",
    });
    const started = performance.now();
    let lastBytes = 0;
    let lastAt = started;
    let received = 0;
    try {
      const url = api.url(`/speedtest/lan?chunks=${chunks}`);
      const headers = {};
      const token = api.token?.();
      if (token) headers.Authorization = `Bearer ${token}`;
      const resp = await fetch(url, {
        headers,
        signal: ctrl.signal,
        cache: "no-store",
      });
      if (!resp.ok || !resp.body) {
        throw new Error(`HTTP ${resp.status}`);
      }
      const reader = resp.body.getReader();
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        received += value.byteLength;
        const now = performance.now();
        if (now - lastAt >= 250) {
          const dt = (now - lastAt) / 1000;
          const elapsedMs = Math.max(1, now - started);
          const curMbps = ((received - lastBytes) * 8) / 1_000_000 / dt;
          const avgMbps = (received * 8) / 1_000_000 / (elapsedMs / 1000);
          lastBytes = received;
          lastAt = now;
          setLanState((s) => ({
            ...s,
            bytes: received,
            elapsedMs,
            currentMbps: curMbps,
            avgMbps,
          }));
        }
      }
      const elapsedMs = Math.max(1, performance.now() - started);
      setLanState({
        running: false,
        finished: true,
        cancelled: false,
        bytes: received,
        total: expectedTotal,
        elapsedMs,
        currentMbps: 0,
        avgMbps: (received * 8) / 1_000_000 / (elapsedMs / 1000),
        error: "",
      });
    } catch (e) {
      const aborted = ctrl.signal.aborted;
      const elapsedMs = Math.max(1, performance.now() - started);
      setLanState((s) => ({
        ...s,
        running: false,
        finished: true,
        cancelled: aborted,
        bytes: received,
        elapsedMs,
        currentMbps: 0,
        avgMbps: (received * 8) / 1_000_000 / (elapsedMs / 1000),
        error: aborted ? "" : e.message || "测速中断",
      }));
    }
  }

  async function startCloudflare() {
    await op.run(
      async () => {
        await api.control("speedtest.start", {
          bytes: Math.round(cfBytesMb) * 1024 * 1024,
          threads: Number(cfThreads),
          runs: Number(cfRuns),
        });
        const next = await api.request("/state");
        cfStateRes.setData(next);
      },
      { write: true, message: "Cloudflare 测速已启动" },
    );
  }

  async function stopCloudflare() {
    await op.run(
      async () => {
        await api.control("speedtest.stop", {});
        const next = await api.request("/state");
        cfStateRes.setData(next);
      },
      { write: true, message: "已停止 Cloudflare 测速" },
    );
  }

  const activeRate =
    run?.mode === "upload" ? run?.upload_bps || 0 : run?.download_bps || 0;

  return (
    <Stack>
      <Tabs value={tab} onChange={(v) => setTab(v || "full")}>
        <Tabs.List mb="md">
          <Tabs.Tab value="full" leftSection={<Gauge size={15} />}>
            跑满了吗
          </Tabs.Tab>
          <Tabs.Tab value="lan" leftSection={<Wifi size={15} />}>
            内网测速
          </Tabs.Tab>
          <Tabs.Tab value="wan" leftSection={<Globe size={15} />}>
            外网测速
          </Tabs.Tab>
        </Tabs.List>

        <Tabs.Panel value="full">
          <LoadState resource={fullRes}>
            <Stack>
              <Panel
                title="持续打流测速（跑满了吗）"
                icon={Gauge}
                right={
                  <Group gap="xs">
                    <Button
                      size="xs"
                      variant="light"
                      leftSection={<Settings2 size={14} />}
                      disabled={run?.running}
                      onClick={() => setProfileModal(true)}
                    >
                      配置管理
                    </Button>
                    <RefreshButton resource={fullRes} disabled={run?.running} />
                  </Group>
                }
              >
                <Stack gap="sm">
                  <Text size="xs" c="dimmed">
                    由设备直接发起多线程 HTTP 打流测试，兼容「跑满了吗」JSON
                    配置且无浏览器跨域限制，可真实测试蜂窝或中继出口峰值带宽。
                  </Text>
                  <SimpleGrid cols={{ base: 1, sm: 2 }}>
                    <Select
                      label="测速配置"
                      placeholder="请先导入或新增配置"
                      value={selectedProfileId || null}
                      disabled={run?.running}
                      data={profiles.map((p) => ({
                        value: String(p.id),
                        label: `${p.name}（↓${p.downloadEndpoints?.length ?? 0} / ↑${p.uploadEndpoints?.length ?? 0}）`,
                      }))}
                      onChange={(v) => setSelectedProfileId(v || "")}
                    />
                    <div>
                      <Text size="xs" fw={500} mb={4}>
                        测速方向
                      </Text>
                      <SegmentedControl
                        fullWidth
                        size="xs"
                        disabled={run?.running}
                        value={mode}
                        onChange={setMode}
                        data={[
                          { value: "download", label: "下载" },
                          { value: "upload", label: "上传" },
                          { value: "bidirectional", label: "双向" },
                        ]}
                      />
                    </div>
                  </SimpleGrid>
                  <SimpleGrid cols={{ base: 1, sm: 2 }}>
                    <div>
                      <Text size="xs" fw={500} mb={4}>
                        持续时长
                      </Text>
                      <SegmentedControl
                        fullWidth
                        size="xs"
                        disabled={run?.running}
                        value={duration}
                        onChange={setDuration}
                        data={[
                          { value: "15000", label: "15 秒" },
                          { value: "30000", label: "30 秒" },
                          { value: "60000", label: "1 分钟" },
                          { value: "unlimited", label: "无限" },
                        ]}
                      />
                    </div>
                    <div>
                      <Text size="xs" fw={500} mb={4}>
                        速率单位
                      </Text>
                      <SegmentedControl
                        fullWidth
                        size="xs"
                        value={unit}
                        onChange={setUnit}
                        data={[
                          { value: "mbps", label: "Mbps" },
                          { value: "mbs", label: "MB/s" },
                        ]}
                      />
                    </div>
                  </SimpleGrid>
                  <Group>
                    {run?.running ? (
                      <Button
                        color="red"
                        leftSection={<Square size={14} />}
                        loading={op.busy}
                        onClick={() => void stopFullSpeed()}
                      >
                        停止测速
                      </Button>
                    ) : (
                      <Button
                        leftSection={<Play size={14} />}
                        loading={op.busy}
                        onClick={() => void startFullSpeed()}
                      >
                        开始测速
                      </Button>
                    )}
                  </Group>
                </Stack>
              </Panel>

              {(run?.running ||
                (run?.samples?.length ?? 0) > 0 ||
                run?.state !== "idle") && (
                <Panel
                  title={run?.running ? "实时测速" : "最近一次测速结果"}
                  right={
                    <Badge
                      color={
                        run?.running
                          ? "blue"
                          : run?.state === "completed"
                            ? "teal"
                            : run?.state === "error"
                              ? "red"
                              : "gray"
                      }
                      variant="light"
                    >
                      {run?.running
                        ? "测速中"
                        : run?.state === "completed"
                          ? "已完成"
                          : run?.state === "stopped"
                            ? "已停止"
                            : "异常"}
                    </Badge>
                  }
                >
                  <Stack gap="sm">
                    <Stack gap={2} align="center">
                      <Text fw={700} style={{ fontSize: 34, lineHeight: 1.15 }}>
                        {formatRate(activeRate, unit)}
                      </Text>
                      <Text size="xs" c="dimmed">
                        {run?.mode === "upload" ? "实时上传" : "实时下载"} ·{" "}
                        {run?.profile_name || "自定义"}
                      </Text>
                    </Stack>
                    <SpeedChart samples={run?.samples} unit={unit} />
                    <SimpleGrid cols={{ base: 1, sm: 3 }}>
                      <Stack gap={2}>
                        <Text size="xs" c="dimmed">
                          下载（当前 / 平均）
                        </Text>
                        <Text size="sm" fw={600}>
                          {formatRate(run?.download_bps, unit)} /{" "}
                          {formatRate(run?.avg_download_bps, unit)}
                        </Text>
                      </Stack>
                      <Stack gap={2}>
                        <Text size="xs" c="dimmed">
                          上传（当前 / 平均）
                        </Text>
                        <Text size="sm" fw={600}>
                          {formatRate(run?.upload_bps, unit)} /{" "}
                          {formatRate(run?.avg_upload_bps, unit)}
                        </Text>
                      </Stack>
                      <Stack gap={2}>
                        <Text size="xs" c="dimmed">
                          已消耗流量 · 耗时
                        </Text>
                        <Text size="sm" fw={600}>
                          {formatBytes(
                            (run?.download_bytes || 0) +
                              (run?.upload_bytes || 0),
                          )}{" "}
                          · {Math.round((run?.elapsed_ms || 0) / 1000)}s
                        </Text>
                      </Stack>
                    </SimpleGrid>
                    {(run?.errors?.length ?? 0) > 0 && (
                      <Alert color="red" variant="light">
                        {run.errors.join("；")}
                      </Alert>
                    )}
                  </Stack>
                </Panel>
              )}
            </Stack>
          </LoadState>
        </Tabs.Panel>

        <Tabs.Panel value="lan">
          <Panel title="内网直连测速（设备 → 浏览器）" icon={Wifi}>
            <Stack gap="md">
              <Text size="xs" c="dimmed">
                由设备实时生成不可压缩数据流（每块 8 MB），测试手机/电脑到 U50
                Pro 的 Wi-Fi 或 USB 局域网带宽，不消耗蜂窝流量。
              </Text>
              <div>
                <Text size="xs" fw={500} mb={4}>
                  测试数据量
                </Text>
                <SegmentedControl
                  size="xs"
                  disabled={lanState.running}
                  value={lanChunks}
                  onChange={setLanChunks}
                  data={[
                    { value: "4", label: "32 MB" },
                    { value: "16", label: "128 MB" },
                    { value: "64", label: "512 MB" },
                    { value: "128", label: "1024 MB" },
                  ]}
                />
              </div>
              <Group>
                {lanState.running ? (
                  <Button
                    color="red"
                    leftSection={<Square size={14} />}
                    onClick={() => lanAbortRef.current?.abort()}
                  >
                    停止内网测速
                  </Button>
                ) : (
                  <Button
                    leftSection={<Play size={14} />}
                    onClick={() => void startLanSpeedtest()}
                  >
                    开始内网测速
                  </Button>
                )}
              </Group>

              {(lanState.running || lanState.finished) && (
                <Stack gap="xs">
                  <Stack gap={2} align="center">
                    <Text fw={700} style={{ fontSize: 36, lineHeight: 1.15 }}>
                      {lanState.avgMbps.toFixed(2)} Mbps
                    </Text>
                    <Text size="xs" c="dimmed">
                      平均速度 · 当前 {lanState.currentMbps.toFixed(2)} Mbps（
                      {(lanState.avgMbps / 8).toFixed(2)} MB/s）
                    </Text>
                  </Stack>
                  {lanState.total > 0 && (
                    <Progress
                      value={Math.min(
                        100,
                        (lanState.bytes / lanState.total) * 100,
                      )}
                      animated={lanState.running}
                    />
                  )}
                  <Text size="xs" c="dimmed" ta="center">
                    已传输 {formatBytes(lanState.bytes)} /{" "}
                    {formatBytes(lanState.total)} ·{" "}
                    {(lanState.elapsedMs / 1000).toFixed(1)} 秒
                    {lanState.cancelled ? "（已取消）" : ""}
                  </Text>
                  {lanState.error && (
                    <Alert color="red" variant="light">
                      {lanState.error}
                    </Alert>
                  )}
                </Stack>
              )}
            </Stack>
          </Panel>
        </Tabs.Panel>

        <Tabs.Panel value="wan">
          <Stack>
            <Panel title="单点外网 URL 测速" icon={Globe}>
              <Stack gap="sm">
                <Text size="xs" c="dimmed">
                  填入任意运营商或测速站的大文件下载链接，由设备直接拉流测试真实外网下行带宽。
                </Text>
                <TextInput
                  label="测速文件 URL"
                  placeholder="https://speed.cloudflare.com/__down?bytes=50000000"
                  value={wanUrl}
                  disabled={run?.running}
                  onChange={(e) => setWanUrl(e.currentTarget.value)}
                />
                <SegmentedControl
                  size="xs"
                  disabled={run?.running}
                  value={wanDuration}
                  onChange={setWanDuration}
                  data={[
                    { value: "15000", label: "15 秒" },
                    { value: "30000", label: "30 秒" },
                    { value: "60000", label: "1 分钟" },
                    { value: "unlimited", label: "无限" },
                  ]}
                />
                <Group>
                  {run?.running ? (
                    <Button
                      color="red"
                      leftSection={<Square size={14} />}
                      onClick={() => void stopFullSpeed()}
                    >
                      停止测速
                    </Button>
                  ) : (
                    <Button
                      leftSection={<Play size={14} />}
                      loading={op.busy}
                      onClick={() => void startSingleWan()}
                    >
                      开始外网测速
                    </Button>
                  )}
                </Group>
                {(run?.running || run?.profile_id === 0) &&
                  run?.state !== "idle" && (
                    <Text size="sm" fw={600}>
                      实时 {formatRate(run?.download_bps, unit)} · 平均{" "}
                      {formatRate(run?.avg_download_bps, unit)} · 已下载{" "}
                      {formatBytes(run?.download_bytes || 0)}
                    </Text>
                  )}
              </Stack>
            </Panel>

            <Panel
              title="Cloudflare 一键测速"
              icon={Download}
              right={
                cf?.route_interface && (
                  <Badge variant="light" color="gray">
                    出口 {cf.route_interface}
                  </Badge>
                )
              }
            >
              <Stack gap="sm">
                <SimpleGrid cols={{ base: 1, sm: 3 }}>
                  <NumberInput
                    label="单次数据量 (MiB)"
                    min={1}
                    max={50}
                    value={cfBytesMb}
                    disabled={cf?.state === "running"}
                    onChange={(v) => setCfBytesMb(Number(v) || 25)}
                  />
                  <NumberInput
                    label="并发线程 (1–5)"
                    min={1}
                    max={5}
                    value={cfThreads}
                    disabled={cf?.state === "running"}
                    onChange={(v) => setCfThreads(Number(v) || 4)}
                  />
                  <Select
                    label="轮次"
                    value={cfRuns}
                    disabled={cf?.state === "running"}
                    data={[
                      { value: "1", label: "1 轮" },
                      { value: "3", label: "3 轮" },
                    ]}
                    onChange={(v) => setCfRuns(v || "1")}
                  />
                </SimpleGrid>
                <Group>
                  {cf?.state === "running" ? (
                    <Button
                      color="red"
                      leftSection={<Square size={14} />}
                      loading={op.busy}
                      onClick={() => void stopCloudflare()}
                    >
                      停止
                    </Button>
                  ) : (
                    <Button
                      variant="light"
                      leftSection={<Play size={14} />}
                      disabled={cf && !cf.supported}
                      loading={op.busy}
                      onClick={() => void startCloudflare()}
                    >
                      启动 Cloudflare 测速
                    </Button>
                  )}
                </Group>
                {cf && cf.state !== "idle" && (
                  <Text size="sm">
                    状态：{cf.state} · 已接收{" "}
                    {formatBytes(cf.received_bytes || 0)} · 均速{" "}
                    {cf.average_mbps != null
                      ? `${Number(cf.average_mbps).toFixed(2)} Mbps`
                      : "—"}
                  </Text>
                )}
              </Stack>
            </Panel>
          </Stack>
        </Tabs.Panel>
      </Tabs>

      <ProfileManagerModal
        opened={profileModal}
        onClose={() => setProfileModal(false)}
        config={config}
        onSave={saveProfiles}
        busy={op.busy}
      />
    </Stack>
  );
}
