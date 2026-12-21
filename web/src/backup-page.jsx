import React, { useEffect, useRef, useState } from "react";
import {
  Alert,
  Badge,
  Box,
  Button,
  Checkbox,
  Divider,
  FileButton,
  Group,
  Loader,
  Modal,
  SimpleGrid,
  Stack,
  Switch,
  Table,
  Text,
} from "@mantine/core";
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  Download,
  FileArchive,
  RotateCcw,
  ShieldCheck,
  Trash2,
  Upload,
} from "lucide-react";
import { formatBytes } from "../core.js";
import { LoadState, RefreshButton } from "./forms.jsx";
import { Panel, notify } from "./ui.jsx";
import { useOperation, usePageApi, useResource } from "./hooks.jsx";

function formatTime(unixSec) {
  if (!unixSec) return "--";
  try {
    return new Date(unixSec * 1000).toLocaleString("zh-CN", {
      hour12: false,
    });
  } catch {
    return String(unixSec);
  }
}

function defaultFilename() {
  const now = new Date();
  const p = (n) => String(n).padStart(2, "0");
  const stamp = `${now.getFullYear()}${p(now.getMonth() + 1)}${p(now.getDate())}-${p(now.getHours())}${p(now.getMinutes())}${p(now.getSeconds())}`;
  return `zwrt-datad-${stamp}.datadBackup`;
}

export function BackupPage() {
  const api = usePageApi();
  const resource = useResource(() => api.request("/backup/status"), []);
  const op = useOperation();

  // Export options
  const [exportOpts, setExportOpts] = useState({
    include_settings: true,
    include_wallpaper: true,
    include_devui: true,
    include_history: false,
    include_cloud: false,
  });

  // Import / Restore state
  const [pickedFile, setPickedFile] = useState(null);
  const [inspecting, setInspecting] = useState(false);
  const [inspectInfo, setInspectInfo] = useState(null);
  const [inspectError, setInspectError] = useState("");
  const [restoreCats, setRestoreCats] = useState([]);
  const [replaceExisting, setReplaceExisting] = useState(true);
  const [restoreModalOpen, setRestoreModalOpen] = useState(false);
  const resetFileRef = useRef(null);
  const inspectSeqRef = useRef(0);

  // Reset state
  const [resetOpts, setResetOpts] = useState({
    settings: true,
    wallpaper: false,
    devui: false,
    history: false,
    cloud: false,
  });
  const [resetModalOpen, setResetModalOpen] = useState(false);

  // Reconnect overlay while zwrt-datad restarts after restore/reset
  const [restartingMsg, setRestartingMsg] = useState("");
  const reconnectTimerRef = useRef(null);

  useEffect(() => {
    return () => {
      if (reconnectTimerRef.current) {
        clearInterval(reconnectTimerRef.current);
      }
    };
  }, []);

  const waitForRestartAndReload = (headline) => {
    setRestartingMsg(headline);
    if (reconnectTimerRef.current) clearInterval(reconnectTimerRef.current);
    let attempts = 0;
    let sawDown = false;
    const started = Date.now();
    const healthUrl = api.url("/healthz");
    reconnectTimerRef.current = setInterval(async () => {
      attempts += 1;
      const elapsed = Date.now() - started;
      if (elapsed < 1200) return;
      const ac = new AbortController();
      const timer = setTimeout(() => ac.abort(), 2000);
      try {
        const res = await fetch(healthUrl, {
          cache: "no-store",
          credentials: "omit",
          signal: ac.signal,
        });
        if (res.ok && (sawDown || elapsed >= 3600)) {
          clearInterval(reconnectTimerRef.current);
          reconnectTimerRef.current = null;
          setRestartingMsg("");
          window.location.reload();
          return;
        }
      } catch {
        sawDown = true;
      } finally {
        clearTimeout(timer);
      }
      if (attempts >= 40) {
        clearInterval(reconnectTimerRef.current);
        reconnectTimerRef.current = null;
        setRestartingMsg("");
        notify("后台重启时间较长，请稍后手动刷新页面确认最新配置", false);
      }
    }, 1000);
  };

  const handleExport = async () => {
    const anySelected = Object.values(exportOpts).some(Boolean);
    if (!anySelected) {
      notify("请至少选择一项需要导出的配置分类", true);
      return;
    }
    await op.run(
      async () => {
        const resp = await api.request("/backup/export", {
          method: "POST",
          body: exportOpts,
          binary: true,
          timeout: 60000,
        });
        const blob = await resp.blob();
        const disp = resp.headers.get("content-disposition") || "";
        const m = /filename="([^"]+)"/.exec(disp);
        const filename = m?.[1] || defaultFilename();
        const url = URL.createObjectURL(blob);
        const a = document.createElement("a");
        a.href = url;
        a.download = filename;
        document.body.appendChild(a);
        a.click();
        a.remove();
        window.setTimeout(() => URL.revokeObjectURL(url), 2000);
        const count = resp.headers.get("x-backup-entry-count");
        notify(
          `配置备份已导出：${filename}（${formatBytes(blob.size)}${count ? ` · ${count} 项` : ""}）`,
          false,
        );
      },
      { write: false },
    );
  };

  const handlePickBackup = async (file) => {
    if (!file) return;
    const seq = ++inspectSeqRef.current;
    setPickedFile(file);
    setInspectInfo(null);
    setInspectError("");
    setInspecting(true);
    try {
      const info = await api.request("/backup/inspect", {
        method: "POST",
        body: file,
        timeout: 60000,
        headers: { "Content-Type": "application/gzip" },
      });
      if (seq !== inspectSeqRef.current) return;
      setInspectInfo(info);
      setRestoreCats((info?.categories || []).map((c) => c.id));
    } catch (e) {
      if (seq !== inspectSeqRef.current) return;
      setInspectError(String(e?.message || e || "备份文件校验失败"));
    } finally {
      if (seq === inspectSeqRef.current) setInspecting(false);
    }
  };

  const clearPickedBackup = () => {
    inspectSeqRef.current += 1;
    setPickedFile(null);
    setInspectInfo(null);
    setInspectError("");
    setInspecting(false);
    setRestoreCats([]);
    resetFileRef.current?.();
  };

  const handleConfirmRestore = async () => {
    if (!pickedFile || restoreCats.length === 0) return;
    setRestoreModalOpen(false);
    await op.run(
      async () => {
        const params = new URLSearchParams();
        params.set("categories", restoreCats.join(","));
        params.set("replace_existing", replaceExisting ? "true" : "false");
        const res = await api.request(`/backup/restore?${params.toString()}`, {
          method: "POST",
          body: pickedFile,
          timeout: 60000,
          headers: { "Content-Type": "application/gzip" },
        });
        notify(res?.message || "配置恢复成功，后台即将重启生效", false);
        clearPickedBackup();
        if (res?.restarting) {
          waitForRestartAndReload("配置已写入，后台服务正在自动重启生效…");
        } else {
          await resource.refresh();
        }
      },
      { write: true },
    );
  };

  const selectedResetCats = Object.entries(resetOpts)
    .filter(([, v]) => v)
    .map(([k]) => k);

  const handleConfirmReset = async () => {
    if (selectedResetCats.length === 0) return;
    setResetModalOpen(false);
    await op.run(
      async () => {
        const res = await api.request("/backup/reset", {
          method: "POST",
          body: {
            categories: selectedResetCats,
            confirm: "RESET",
          },
          timeout: 60000,
        });
        notify(res?.message || "设置已重置，后台即将重启生效", false);
        if (res?.restarting) {
          waitForRestartAndReload("已清除选定配置，后台服务正在自动重启恢复默认…");
        } else {
          await resource.refresh();
        }
      },
      { write: true },
    );
  };

  const data = resource.data;
  const categories = data?.categories || [];
  const catById = Object.fromEntries(categories.map((c) => [c.id, c]));
  const selectedExportCount = [
    ["include_settings", "settings"],
    ["include_wallpaper", "wallpaper"],
    ["include_devui", "devui"],
    ["include_history", "history"],
    ["include_cloud", "cloud"],
  ].reduce((sum, [optKey, catId]) => sum + (exportOpts[optKey] ? (catById[catId]?.count ?? 0) : 0), 0);

  return (
    <Stack>
      <LoadState resource={resource}>
        {/* 1. 导出配置备份 */}
        <Panel
          title="导出配置备份"
          icon={Archive}
          right={
            <Group gap="xs" wrap="nowrap">
              <Badge size="sm" variant="light" color="blue">
                {data?.file_count ?? 0} 项 · {formatBytes(data?.total_bytes ?? 0)}
              </Badge>
              <RefreshButton
                resource={resource}
                loading={resource.loading}
                style={{ flexShrink: 0 }}
              />
            </Group>
          }
        >
          <Stack gap="sm">
            <Text size="xs" c="dimmed">
              将当前设备的持久化配置打包为 gzip 压缩的 <Text span fw={600} ff="monospace">.datadBackup</Text> 文件，内置逐项 SHA-256 完整性校验；后续新增功能配置也会自动纳入管理。
            </Text>

            <SimpleGrid cols={{ base: 1, sm: 2 }} spacing="xs">
              {[
                ["include_settings", "settings", "核心功能配置", "中继、养猫配置、广告过滤、租约、TTL、CPU、电池、定时任务、主题及扩展配置"],
                ["include_wallpaper", "wallpaper", "WebUI 背景壁纸", "已上传的后台网页背景图片"],
                ["include_devui", "devui", "屏幕 UI 外观配置", "DevUI 主题色、毛玻璃参数、自启设置与屏幕壁纸"],
                ["include_history", "history", "历史统计与记录（可选）", "历史流量统计、电池曲线与操作日志"],
                ["include_cloud", "cloud", "NMS 远程管理凭证（敏感）", "包含设备远程接入凭据，跨机迁移时建议不勾选"],
              ].map(([key, catId, label, desc]) => {
                const info = catById[catId];
                return (
                  <Box
                    key={key}
                    p="xs"
                    style={{
                      borderRadius: "var(--mantine-radius-md)",
                      border: "1px solid var(--mantine-color-default-border)",
                    }}
                  >
                    <Group justify="space-between" align="flex-start" gap="xs" wrap="nowrap">
                      <Checkbox
                        size="xs"
                        label={
                          <Text size="xs" fw={600}>
                            {label}
                          </Text>
                        }
                        description={desc}
                        checked={exportOpts[key]}
                        onChange={(e) => {
                          const checked = e.currentTarget.checked;
                          setExportOpts((prev) => ({
                            ...prev,
                            [key]: checked,
                          }));
                        }}
                      />
                      <Badge
                        size="xs"
                        variant="light"
                        color={info?.count ? "teal" : "gray"}
                        style={{ flexShrink: 0 }}
                      >
                        {info?.count ?? 0} 项 · {formatBytes(info?.bytes ?? 0)}
                      </Badge>
                    </Group>
                  </Box>
                );
              })}
            </SimpleGrid>

            <Group justify="space-between" align="center" wrap="wrap" gap="xs">
              <Text size="xs" c="dimmed">
                {data?.excluded_note || ""}
              </Text>
              <Button
                size="xs"
                leftSection={<Download size={14} />}
                disabled={selectedExportCount === 0 || op.busy}
                loading={op.busy}
                onClick={handleExport}
              >
                导出 .datadBackup 备份{selectedExportCount > 0 ? `（${selectedExportCount} 项）` : ""}
              </Button>
            </Group>

            {categories.some((c) => c.items?.length > 0) && (
              <>
                <Divider label="当前已识别的配置项" labelPosition="left" />
                <Table.ScrollContainer minWidth={460}>
                  <Table striped highlightOnHover verticalSpacing="xs" fz="xs">
                    <Table.Thead>
                      <Table.Tr>
                        <Table.Th>配置项</Table.Th>
                        <Table.Th>分类</Table.Th>
                        <Table.Th>文件</Table.Th>
                        <Table.Th ta="right">大小</Table.Th>
                      </Table.Tr>
                    </Table.Thead>
                    <Table.Tbody>
                      {categories.flatMap((cat) =>
                        (cat.items || []).map((item) => (
                          <Table.Tr key={`${item.scope}:${item.path}`}>
                            <Table.Td>
                              <Group gap={6} wrap="nowrap">
                                <Text size="xs" fw={500}>
                                  {item.label}
                                </Text>
                                {item.auto_discovered && (
                                  <Badge size="xs" variant="dot" color="grape">
                                    自动识别
                                  </Badge>
                                )}
                              </Group>
                            </Table.Td>
                            <Table.Td>
                              <Badge size="xs" variant="light" color="gray">
                                {cat.label}
                              </Badge>
                            </Table.Td>
                            <Table.Td>
                              <Text size="xs" ff="monospace" c="dimmed">
                                {item.path}
                              </Text>
                            </Table.Td>
                            <Table.Td ta="right">
                              <Text size="xs" ff="monospace">
                                {formatBytes(item.bytes)}
                              </Text>
                            </Table.Td>
                          </Table.Tr>
                        )),
                      )}
                    </Table.Tbody>
                  </Table>
                </Table.ScrollContainer>
              </>
            )}
          </Stack>
        </Panel>

        {/* 2. 导入与恢复配置 */}
        <Panel
          title="导入与恢复配置"
          icon={Upload}
          right={
            inspectInfo ? (
              <Badge size="sm" color="teal" variant="light" leftSection={<ShieldCheck size={12} />}>
                校验通过
              </Badge>
            ) : null
          }
        >
          <Stack gap="sm">
            <Text size="xs" c="dimmed">
              选择先前导出的 <Text span fw={600} ff="monospace">.datadBackup</Text> 文件后，系统会先校验完整性并展示清单，确认后才会写入并重启后台服务使配置生效。
            </Text>

            <Group gap="xs" wrap="wrap">
              <FileButton
                resetRef={resetFileRef}
                onChange={handlePickBackup}
                accept=".datadBackup,.datadbackup,.gz,application/gzip,application/octet-stream"
              >
                {(props) => (
                  <Button
                    {...props}
                    size="xs"
                    variant="light"
                    leftSection={<FileArchive size={14} />}
                    loading={inspecting}
                  >
                    {pickedFile ? "更换备份文件" : "选择 .datadBackup 文件"}
                  </Button>
                )}
              </FileButton>
              {pickedFile && (
                <>
                  <Text size="xs" ff="monospace" c="dimmed">
                    {pickedFile.name} ({formatBytes(pickedFile.size)})
                  </Text>
                  <Button size="xs" variant="subtle" color="gray" onClick={clearPickedBackup}>
                    清除
                  </Button>
                </>
              )}
            </Group>

            {inspectError && (
              <Alert color="red" variant="light" icon={<AlertTriangle size={16} />} title="备份文件校验失败">
                {inspectError}
              </Alert>
            )}

            {inspectInfo && (
              <Box
                p="sm"
                style={{
                  borderRadius: "var(--mantine-radius-md)",
                  border: "1px solid var(--mantine-color-teal-6)",
                  background: "rgba(18, 184, 134, 0.06)",
                }}
              >
                <Stack gap="xs">
                  <Group justify="space-between" wrap="wrap" gap="xs">
                    <Group gap={6}>
                      <CheckCircle2 size={15} />
                      <Text size="xs" fw={600}>
                        备份清单校验通过（共 {inspectInfo.entry_count} 项，原始大小 {formatBytes(inspectInfo.total_raw_bytes)}）
                      </Text>
                    </Group>
                    <Text size="xs" c="dimmed">
                      导出时间：{formatTime(inspectInfo.created_at)} · 机型：{inspectInfo.model || "--"} · 版本：{inspectInfo.app_version || "--"}
                    </Text>
                  </Group>

                  <Group gap="sm" wrap="wrap">
                    {(inspectInfo.categories || []).length === 0 ? (
                      <Text size="xs" c="dimmed">
                        该备份文件不包含可恢复的配置分类。
                      </Text>
                    ) : (
                      (inspectInfo.categories || []).map((cat) => (
                        <Checkbox
                          key={cat.id}
                          size="xs"
                          label={`${cat.label} (${cat.count} 项 · ${formatBytes(cat.bytes)})`}
                          checked={restoreCats.includes(cat.id)}
                          onChange={(e) => {
                            const on = e.currentTarget.checked;
                            setRestoreCats((prev) =>
                              on ? [...new Set([...prev, cat.id])] : prev.filter((x) => x !== cat.id),
                            );
                          }}
                        />
                      ))
                    )}
                  </Group>

                  <Group justify="space-between" align="center" wrap="wrap" gap="xs">
                    <Switch
                      size="xs"
                      label="覆盖清理未包含在备份中的旧配置（推荐）"
                      checked={replaceExisting}
                      onChange={(e) => setReplaceExisting(e.currentTarget.checked)}
                    />
                    <Button
                      size="xs"
                      color="teal"
                      leftSection={<Upload size={14} />}
                      disabled={restoreCats.length === 0 || op.busy}
                      loading={op.busy}
                      onClick={() => setRestoreModalOpen(true)}
                    >
                      恢复选中配置
                    </Button>
                  </Group>
                </Stack>
              </Box>
            )}
          </Stack>
        </Panel>

        {/* 3. 重置设置 */}
        <Panel title="重置设置" icon={RotateCcw}>
          <Stack gap="sm">
            <Alert color="orange" variant="light" icon={<AlertTriangle size={16} />} title="谨慎操作">
              重置会删除选中分类的持久化配置并自动重启后台服务，恢复为默认状态。不会删除 datad 程序、屏幕 UI 本体、养猫核心/规则库、EFS 备份、NES 游戏及设备密钥。
            </Alert>

            <Group gap="md" wrap="wrap">
              {[
                ["settings", "核心功能配置"],
                ["wallpaper", "WebUI 背景壁纸"],
                ["devui", "屏幕 UI 外观配置"],
                ["history", "历史统计与记录"],
                ["cloud", "NMS 远程管理凭证"],
              ].map(([id, label]) => {
                const info = catById[id];
                return (
                  <Checkbox
                    key={id}
                    size="xs"
                    label={`${label} (${info?.count ?? 0})`}
                    checked={resetOpts[id]}
                    onChange={(e) => {
                      const checked = e.currentTarget.checked;
                      setResetOpts((prev) => ({
                        ...prev,
                        [id]: checked,
                      }));
                    }}
                  />
                );
              })}
            </Group>

            <Group justify="flex-end">
              <Button
                size="xs"
                color="red"
                variant="light"
                leftSection={<Trash2 size={14} />}
                disabled={selectedResetCats.length === 0 || op.busy}
                loading={op.busy}
                onClick={() => setResetModalOpen(true)}
              >
                重置所选设置
              </Button>
            </Group>
          </Stack>
        </Panel>
      </LoadState>

      {/* 恢复确认弹窗 */}
      <Modal
        opened={restoreModalOpen}
        onClose={() => setRestoreModalOpen(false)}
        title="确认恢复配置"
        centered
      >
        <Stack gap="sm">
          <Text size="sm">
            即将从 <Text span fw={600}>{pickedFile?.name}</Text> 恢复选中的 {restoreCats.length} 个分类配置，后台服务将在写入完成后自动重启（约 3–5 秒）使全部配置生效。
          </Text>
          <Group justify="flex-end" gap="xs">
            <Button size="xs" variant="default" onClick={() => setRestoreModalOpen(false)}>
              取消
            </Button>
            <Button size="xs" color="teal" onClick={handleConfirmRestore}>
              确认恢复并重启服务
            </Button>
          </Group>
        </Stack>
      </Modal>

      {/* 重置确认弹窗 */}
      <Modal
        opened={resetModalOpen}
        onClose={() => setResetModalOpen(false)}
        title="确认重置设置"
        centered
      >
        <Stack gap="sm">
          <Text size="sm">
            确认要重置所选的 {selectedResetCats.length} 个配置分类吗？此操作无法撤销（建议先导出 <Text span ff="monospace">.datadBackup</Text> 备份），重置完成后后台服务将自动重启恢复默认配置。
          </Text>
          <Group justify="flex-end" gap="xs">
            <Button size="xs" variant="default" onClick={() => setResetModalOpen(false)}>
              取消
            </Button>
            <Button size="xs" color="red" onClick={handleConfirmReset}>
              确认重置
            </Button>
          </Group>
        </Stack>
      </Modal>

      {/* 重启自动重连遮罩 */}
      <Modal
        opened={Boolean(restartingMsg)}
        onClose={() => {}}
        withCloseButton={false}
        closeOnClickOutside={false}
        closeOnEscape={false}
        centered
        size="sm"
      >
        <Stack align="center" gap="sm" py="sm">
          <Loader size="md" />
          <Text size="sm" fw={600} ta="center">
            {restartingMsg}
          </Text>
          <Text size="xs" c="dimmed" ta="center">
            等待服务重新上线后将自动刷新页面…
          </Text>
        </Stack>
      </Modal>
    </Stack>
  );
}
