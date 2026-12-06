import React, { useEffect, useRef, useState } from "react";
import {
  ActionIcon,
  Badge,
  Box,
  Button,
  Group,
  Progress,
  SimpleGrid,
  Stack,
  Text,
  TextInput,
  Tooltip,
} from "@mantine/core";
import {
  ArrowDown,
  ArrowUp,
  Ban,
  Cable,
  Clock,
  Edit3,
  Pin,
  ShieldCheck,
  Users,
  Wifi,
} from "lucide-react";
import { display, formatBytes } from "../core.js";
import { useOperation, usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { Panel, useServices } from "./ui.jsx";
import {
  StaticLeaseModal,
  staticLeaseErrorText,
} from "./static-leases-ui.jsx";

function formatRate(bps) {
  const n = Number(bps);
  if (!Number.isFinite(n) || n < 0) return "—";
  if (n < 1024) return `${Math.round(n)} B/s`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(n < 102400 ? 1 : 0)} KB/s`;
  if (n < 1024 * 1024 * 1024)
    return `${(n / (1024 * 1024)).toFixed(n < 10 * 1024 * 1024 ? 2 : 1)} MB/s`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB/s`;
}

function formatDuration(sec) {
  const s = Number(sec);
  if (!Number.isFinite(s) || s < 0) return "—";
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = Math.floor(s % 60);
  if (d > 0) return `${d}天 ${h}时 ${m}分`;
  if (h > 0) return `${h}时 ${m}分`;
  if (m > 0) return `${m}分 ${r}秒`;
  return `${r}秒`;
}

function formatBitrate(kbps) {
  const n = Number(kbps);
  if (!Number.isFinite(n) || n <= 0) return null;
  if (n >= 1000) return `${(n / 1000).toFixed(n % 1000 === 0 ? 0 : 1)} Mbps`;
  return `${n} kbps`;
}

function connLabel(c) {
  if (c.conn === "usb" || c.band === "USB") return "USB 有线";
  if (c.conn === "lan") return "有线 LAN";
  if (c.band === "5G") return "Wi-Fi 5G";
  if (c.band === "2.4G") return "Wi-Fi 2.4G";
  return "Wi-Fi";
}

function isWired(c) {
  return c.conn === "usb" || c.conn === "lan" || c.band === "USB";
}

function ipToSortKey(ip) {
  if (typeof ip !== "string") return 0xffffffff;
  const parts = ip.trim().split(".");
  if (parts.length !== 4) return 0xffffffff;
  let n = 0;
  for (const p of parts) {
    const v = Number(p);
    if (!Number.isInteger(v) || v < 0 || v > 255) return 0xffffffff;
    n = n * 256 + v;
  }
  return n;
}

async function loadClients(api, withAccess) {
  const [state, access, staticLeases] = await Promise.all([
    api.request("/state"),
    withAccess
      ? api.control("client.access").catch(() => null)
      : Promise.resolve(null),
    api.request("/lan/static-leases").catch(() => null),
  ]);
  return { state, access, staticLeases };
}

export function ClientsPage() {
  const api = usePageApi(),
    { ask, connection, navigate } = useServices(),
    op = useOperation(),
    controls = connection?.capabilities?.controls ?? [],
    canAccess = controls.includes("client.access"),
    canBlock = controls.includes("client.block"),
    canUnblock = controls.includes("client.unblock"),
    canRename = controls.includes("client.rename"),
    [live, setLive] = useState(null),
    [bindModal, setBindModal] = useState(null),
    resource = useResource(() => loadClients(api, canAccess), [canAccess]),
    busyRef = useRef(false);

  busyRef.current = op.busy;

  useEffect(() => {
    if (resource.data) setLive(resource.data);
  }, [resource.data]);

  // Live 3s on-demand polling while this page is open so hostapd is only
  // queried while viewing clients (0% background CPU on other pages).
  useEffect(() => {
    let active = true;
    const timer = setInterval(async () => {
      if (!active || busyRef.current || document.hidden) return;
      try {
        if (canAccess) {
          const access = await api.control("client.access");
          if (active) setLive((prev) => ({ ...(prev ?? {}), access }));
        } else {
          const state = await api.request("/state");
          if (active) setLive((prev) => ({ ...(prev ?? {}), state }));
        }
      } catch {
        // Ignore transient poll errors; initial resource handles hard failures.
      }
    }, 3000);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [api, canAccess]);

  const data = live ?? resource.data;
  const stateClients = data?.state?.clients ?? {};
  const accessClients = data?.access ?? {};
  const rawList =
    Array.isArray(accessClients.list)
      ? accessClients.list
      : Array.isArray(stateClients.list)
        ? stateClients.list
        : [];
  const blocked = Array.isArray(accessClients.blocked)
    ? accessClients.blocked
    : Array.isArray(stateClients.blocked)
      ? stateClients.blocked
      : [];

  // Stable deterministic ordering (Wi-Fi then wired, IPv4 ascending, MAC) so
  // client cards stay fixed in place while live speeds and traffic update.
  const clients = [...rawList].sort((a, b) => {
    const wa = isWired(a) ? 1 : 0;
    const wb = isWired(b) ? 1 : 0;
    if (wa !== wb) return wa - wb;
    const ia = ipToSortKey(a.ip);
    const ib = ipToSortKey(b.ip);
    if (ia !== ib) return ia - ib;
    return String(a.mac || "").localeCompare(String(b.mac || ""));
  });

  const staticLeasesData = data?.staticLeases ?? null;
  const staticSupported = Boolean(staticLeasesData?.supported);
  const leaseByMac = Object.fromEntries(
    (Array.isArray(staticLeasesData?.leases) ? staticLeasesData.leases : []).map(
      (l) => [String(l.mac || "").toLowerCase(), l],
    ),
  );
  const lanHint =
    staticLeasesData?.dhcp_start && staticLeasesData?.dhcp_end
      ? `${staticLeasesData.dhcp_start} – ${staticLeasesData.dhcp_end}（网关 ${staticLeasesData.ip ?? "—"}）`
      : staticLeasesData?.ip
        ? `网关 ${staticLeasesData.ip} / ${staticLeasesData.netmask ?? "255.255.255.0"}`
        : "";

  async function saveStaticLease(payload) {
    let saved = null;
    await op.run(
      async () => {
        const res = await api.request("/lan/static-leases", {
          method: "POST",
          body: payload,
        });
        if (res?.error) throw new Error(staticLeaseErrorText(res.error));
        saved = res;
        setLive((prev) => ({ ...(prev ?? {}), staticLeases: res }));
        return res;
      },
      {
        write: true,
        message: () => `已绑定 ${payload.mac.toLowerCase()} → ${payload.ip}（重连后生效）`,
      },
    );
    if (!saved) throw new Error("保存失败");
  }

  async function removeStaticLease(mac) {
    let removed = null;
    await op.run(
      async () => {
        const res = await api.request("/lan/static-leases/remove", {
          method: "POST",
          body: { mac },
        });
        if (res?.error) throw new Error(staticLeaseErrorText(res.error));
        removed = res;
        setLive((prev) => ({ ...(prev ?? {}), staticLeases: res }));
        return res;
      },
      {
        write: true,
        message: () => "已解除固定 IP 绑定",
      },
    );
    if (!removed) throw new Error("解除失败");
  }

  const wifiCount = clients.filter((c) => !isWired(c)).length;
  const wiredCount = clients.length - wifiCount;
  const totalRxSpeed = clients.reduce(
    (acc, c) => acc + (Number(c.rx_speed) || 0),
    0,
  );
  const totalTxSpeed = clients.reduce(
    (acc, c) => acc + (Number(c.tx_speed) || 0),
    0,
  );
  const totalBytes = clients.reduce(
    (acc, c) => acc + (Number(c.rx_bytes) || 0) + (Number(c.tx_bytes) || 0),
    0,
  );

  async function handleBlock(c) {
    const ok = await ask({
      title: "拉黑此设备？",
      body: (
        <Text size="sm">
          将阻止 {c.name || c.mac}（{c.mac}）继续接入网络。之后可在下方黑名单中解除。
        </Text>
      ),
    });
    if (!ok) return;
    await op.run(
      async () => {
        await api.control("client.block", { mac: c.mac });
        await resource.refresh();
      },
      { write: true, message: () => "已将设备加入黑名单" },
    );
  }

  async function handleUnblock(mac) {
    const ok = await ask({
      title: "解除拉黑？",
      body: <Text size="sm">允许 {mac} 重新连接到设备网络？</Text>,
    });
    if (!ok) return;
    await op.run(
      async () => {
        await api.control("client.unblock", { mac });
        await resource.refresh();
      },
      { write: true, message: () => "已从黑名单移除" },
    );
  }

  async function handleRename(c) {
    let nextName = c.name || "";
    const ok = await ask({
      title: "修改设备名称",
      body: (
        <TextInput
          label={`MAC: ${c.mac}`}
          defaultValue={nextName}
          placeholder="输入自定义设备名称"
          onChange={(e) => {
            nextName = e.target.value;
          }}
          data-autofocus
        />
      ),
      validate: () => {
        const trimmed = nextName.trim();
        if (!trimmed || trimmed.length > 32)
          throw new Error("名称长度需为 1–32 个字符");
      },
    });
    if (!ok) return;
    await op.run(
      async () => {
        await api.control("client.rename", {
          mac: c.mac,
          name: nextName.trim(),
        });
        await resource.refresh();
      },
      { write: true, message: () => "设备名称已更新" },
    );
  }

  return (
    <Stack gap="md">
      <LoadState resource={resource}>
        <SimpleGrid cols={{ base: 2, sm: 4 }} spacing="sm">
          <Box className="metric-box">
            <Text size="xs" c="dimmed">
              在线设备
            </Text>
            <Text size="lg" fw={700} mt={2}>
              {clients.length} 台
            </Text>
            <Text size="xs" c="dimmed" mt={2}>
              Wi-Fi {wifiCount} · 有线 {wiredCount}
            </Text>
          </Box>
          <Box className="metric-box">
            <Text size="xs" c="dimmed">
              客户端实时下行
            </Text>
            <Text size="lg" fw={700} c="cyan" mt={2}>
              ↓ {formatRate(totalRxSpeed)}
            </Text>
            <Text size="xs" c="dimmed" mt={2}>
              每 3 秒按需刷新
            </Text>
          </Box>
          <Box className="metric-box">
            <Text size="xs" c="dimmed">
              客户端实时上行
            </Text>
            <Text size="lg" fw={700} c="violet" mt={2}>
              ↑ {formatRate(totalTxSpeed)}
            </Text>
            <Text size="xs" c="dimmed" mt={2}>
              含硬件加速流量
            </Text>
          </Box>
          <Box className="metric-box">
            <Text size="xs" c="dimmed">
              在线设备合计流量
            </Text>
            <Text size="lg" fw={700} mt={2}>
              {formatBytes(totalBytes)}
            </Text>
            <Text size="xs" c="dimmed" mt={2}>
              本次运行统计
            </Text>
          </Box>
        </SimpleGrid>

        <Panel
          title={`已连客户端 (${clients.length})`}
          icon={Users}
          right={
            <Group gap="xs">
              <Button
                size="compact-xs"
                variant="light"
                leftSection={<Wifi size={13} />}
                onClick={() => navigate("wifi")}
              >
                热点设置
              </Button>
              <RefreshButton resource={resource} disabled={op.busy} />
            </Group>
          }
        >
          {clients.length === 0 ? (
            <Text size="sm" c="dimmed">
              当前没有在线客户端。
            </Text>
          ) : (
            <Stack gap="sm">
              {clients.map((c) => {
                const wired = isWired(c);
                const hasStats = !!c.stats_available;
                const rxB = Number(c.rx_bytes) || 0;
                const txB = Number(c.tx_bytes) || 0;
                const sumB = rxB + txB;
                const share =
                  totalBytes > 0 ? Math.min(100, (sumB * 100) / totalBytes) : 0;
                const dlRate = formatBitrate(c.rx_bitrate_kbps);
                const ulRate = formatBitrate(c.tx_bitrate_kbps);
                const macKey = String(c.mac || "").toLowerCase();
                const boundLease = leaseByMac[macKey] ?? null;
                return (
                  <Box
                    key={c.mac || c.ip}
                    p="sm"
                    style={{
                      borderRadius: "var(--mantine-radius-md)",
                      border: "1px solid var(--mantine-color-default-border)",
                      background: "var(--mantine-color-default-hover)",
                    }}
                  >
                    <Group justify="space-between" align="flex-start" wrap="wrap" gap="xs">
                      <Group gap="xs" wrap="nowrap">
                        {wired ? (
                          <Cable size={18} />
                        ) : (
                          <Wifi size={18} />
                        )}
                        <Stack gap={2}>
                          <Group gap={6} wrap="wrap">
                            <Text fw={700} size="sm">
                              {c.name || "未命名设备"}
                            </Text>
                            <Badge
                              size="xs"
                              variant="light"
                              color={wired ? "teal" : c.band === "5G" ? "cyan" : "blue"}
                            >
                              {connLabel(c)}
                            </Badge>
                            {boundLease && (
                              <Badge
                                size="xs"
                                variant="light"
                                color={boundLease.active ? "indigo" : "orange"}
                                leftSection={<Pin size={10} />}
                              >
                                {boundLease.ip === c.ip
                                  ? "已固定 IP"
                                  : `固定 → ${boundLease.ip}`}
                              </Badge>
                            )}
                            {c.signal != null && (
                              <Badge size="xs" variant="outline" color="gray">
                                {c.signal} dBm
                              </Badge>
                            )}
                          </Group>
                          <Group gap="xs" wrap="wrap">
                            <Text size="xs" c="dimmed" ff="monospace">
                              {display(c.ip)}
                            </Text>
                            <Text size="xs" c="dimmed" ff="monospace">
                              {display(c.mac)}
                            </Text>
                            {c.connected_time != null && (
                              <Group gap={3} wrap="nowrap">
                                <Clock size={11} />
                                <Text size="xs" c="dimmed">
                                  在线 {formatDuration(c.connected_time)}
                                </Text>
                              </Group>
                            )}
                          </Group>
                        </Stack>
                      </Group>

                      <Group gap="xs">
                        {canRename && (
                          <Tooltip label="重命名">
                            <ActionIcon
                              size="sm"
                              variant="subtle"
                              disabled={op.busy}
                              onClick={() => void handleRename(c)}
                            >
                              <Edit3 size={14} />
                            </ActionIcon>
                          </Tooltip>
                        )}
                        {staticSupported && c.mac && (
                          <Button
                            size="compact-xs"
                            variant={boundLease ? "light" : "default"}
                            color={boundLease ? "blue" : "gray"}
                            leftSection={<Pin size={12} />}
                            disabled={op.busy}
                            onClick={() =>
                              setBindModal({
                                mac: c.mac,
                                ip: boundLease?.ip || c.ip || "",
                                name: boundLease?.name || c.name || "",
                                lockMac: true,
                                existing: Boolean(boundLease),
                              })
                            }
                          >
                            {boundLease ? "固定 IP" : "绑定 IP"}
                          </Button>
                        )}
                        {canBlock && (
                          <Button
                            size="compact-xs"
                            variant="light"
                            color="red"
                            leftSection={<Ban size={12} />}
                            disabled={op.busy}
                            onClick={() => void handleBlock(c)}
                          >
                            拉黑
                          </Button>
                        )}
                      </Group>
                    </Group>

                    {hasStats ? (
                      <Stack gap={6} mt="xs">
                        <SimpleGrid cols={{ base: 2, sm: 4 }} spacing="xs">
                          <Group gap={4} wrap="nowrap">
                            <ArrowDown size={13} color="var(--mantine-color-cyan-5)" />
                            <Text size="xs" c="dimmed">
                              下行
                            </Text>
                            <Text size="xs" fw={700} c="cyan">
                              {formatRate(c.rx_speed)}
                            </Text>
                          </Group>
                          <Group gap={4} wrap="nowrap">
                            <ArrowUp size={13} color="var(--mantine-color-violet-5)" />
                            <Text size="xs" c="dimmed">
                              上行
                            </Text>
                            <Text size="xs" fw={700} c="violet">
                              {formatRate(c.tx_speed)}
                            </Text>
                          </Group>
                          <Text size="xs" c="dimmed">
                            已用下行{" "}
                            <Text span fw={600} c="var(--mantine-color-text)">
                              {formatBytes(rxB)}
                            </Text>
                          </Text>
                          <Text size="xs" c="dimmed">
                            已用上行{" "}
                            <Text span fw={600} c="var(--mantine-color-text)">
                              {formatBytes(txB)}
                            </Text>
                          </Text>
                        </SimpleGrid>

                        <Group justify="space-between" gap="xs" wrap="wrap">
                          <Group gap="sm" wrap="wrap">
                            <Text size="xs" c="dimmed">
                              合计流量{" "}
                              <Text span fw={700} c="var(--mantine-color-text)">
                                {formatBytes(sumB)}
                              </Text>
                              {totalBytes > 0 ? ` (${share.toFixed(0)}%)` : ""}
                            </Text>
                            {(dlRate || ulRate) && (
                              <Text size="xs" c="dimmed">
                                协商速率 {dlRate ?? "—"} / {ulRate ?? "—"}
                              </Text>
                            )}
                            {c.iface && (
                              <Text size="xs" c="dimmed" ff="monospace">
                                {c.iface}
                              </Text>
                            )}
                          </Group>
                        </Group>
                        {totalBytes > 0 && (
                          <Progress
                            value={share}
                            size="xs"
                            radius="xl"
                            color={wired ? "teal" : "cyan"}
                          />
                        )}
                      </Stack>
                    ) : (
                      <Text size="xs" c="dimmed" mt="xs">
                        暂无单设备流量计数（等待接口采样或多台有线设备共用接口）。
                      </Text>
                    )}
                  </Box>
                );
              })}
            </Stack>
          )}
        </Panel>

        <Panel title={`黑名单 (${blocked.length})`} icon={ShieldCheck}>
          {blocked.length === 0 ? (
            <Text size="sm" c="dimmed">
              黑名单为空。
            </Text>
          ) : (
            <Stack gap="xs">
              {blocked.map((mac) => (
                <Group key={mac} justify="space-between">
                  <Text size="sm" ff="monospace">
                    {mac}
                  </Text>
                  {canUnblock && (
                    <Button
                      size="compact-xs"
                      variant="light"
                      disabled={op.busy}
                      onClick={() => void handleUnblock(mac)}
                    >
                      解除拉黑
                    </Button>
                  )}
                </Group>
              ))}
            </Stack>
          )}
        </Panel>
      </LoadState>
      <StaticLeaseModal
        opened={Boolean(bindModal)}
        onClose={() => setBindModal(null)}
        initial={bindModal}
        lanHint={lanHint}
        busy={op.busy}
        onSave={saveStaticLease}
        onRemove={removeStaticLease}
      />
    </Stack>
  );
}
