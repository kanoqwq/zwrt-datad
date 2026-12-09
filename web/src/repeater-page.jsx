import React, { useEffect, useState } from "react";
import {
  ActionIcon,
  Alert,
  Badge,
  Box,
  Button,
  Group,
  Modal,
  PasswordInput,
  Progress,
  SegmentedControl,
  Select,
  SimpleGrid,
  Stack,
  Switch,
  Table,
  Text,
  TextInput,
  Tooltip,
} from "@mantine/core";
import {
  AlertTriangle,
  GitBranch,
  Lock,
  LockOpen,
  PlugZap,
  Plus,
  RefreshCw,
  Search,
  Settings2,
  Trash2,
  Unplug,
  Wifi,
} from "lucide-react";
import { useOperation, usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { InfoGrid, Panel, notify, useServices } from "./ui.jsx";

const STATE_META = {
  connected: { label: "已中继上网", color: "teal" },
  acquiring_ip: { label: "正在获取 IP", color: "cyan" },
  authenticating: { label: "正在认证", color: "blue" },
  connecting: { label: "正在连接上游", color: "blue" },
  subnet_conflict: { label: "网段冲突", color: "red" },
  disabled: { label: "未启用", color: "gray" },
};

const SECURITY_OPTIONS = [
  { value: "auto", label: "自动（WPA2 / WPA3 兼容）" },
  { value: "wpa2", label: "WPA2-PSK" },
  { value: "wpa3", label: "WPA3-SAE" },
  { value: "open", label: "开放网络（无密码）" },
];

const ROUTE_MODE_OPTIONS = [
  {
    value: "all_except_cellular",
    label: "默认走中继",
  },
  {
    value: "only_selected_repeater",
    label: "默认走蜂窝",
  },
];

function normalizeMacInput(raw) {
  const cleaned = String(raw || "")
    .trim()
    .replaceAll("-", ":")
    .toLowerCase();
  return /^([0-9a-f]{2}:){5}[0-9a-f]{2}$/.test(cleaned) ? cleaned : "";
}

function clientConnLabel(c) {
  if (c.conn === "usb" || c.band === "USB") return "USB 有线";
  if (c.conn === "lan") return "有线 LAN";
  if (c.band === "5G") return "Wi-Fi 5GHz";
  if (c.band === "2.4G") return "Wi-Fi 2.4GHz";
  return "Wi-Fi";
}

function wifiBandLabel(band) {
  if (band === "5G") return "5GHz";
  if (band === "2.4G") return "2.4GHz";
  if (band === "6G") return "6GHz";
  return band || "Wi-Fi";
}

function isClientWired(c) {
  return c.conn === "usb" || c.conn === "lan" || c.band === "USB";
}

function signalPercent(dbm) {
  if (dbm == null || !Number.isFinite(dbm)) return 0;
  return Math.max(5, Math.min(100, Math.round(((dbm + 95) / 60) * 100)));
}

function signalColor(dbm) {
  if (dbm == null) return "gray";
  if (dbm >= -55) return "teal";
  if (dbm >= -70) return "blue";
  if (dbm >= -82) return "orange";
  return "red";
}

export function RepeaterPage() {
  const api = usePageApi();
  const { navigate } = useServices();
  const op = useOperation();
  const resource = useResource(() => api.request("/wifi-repeater"), []);
  const stateRes = useResource(
    () => api.request("/state").catch(() => null),
    [],
  );
  const data = resource.data;

  const [scanning, setScanning] = useState(false);
  const [networks, setNetworks] = useState([]);
  const [ssid, setSsid] = useState("");
  const [password, setPassword] = useState("");
  const [security, setSecurity] = useState("auto");
  const [bssid, setBssid] = useState("");
  const [autoFailover, setAutoFailover] = useState(true);
  const [blockV6, setBlockV6] = useState(true);
  const [ipv6Enabled, setIpv6Enabled] = useState(true);
  const [formInit, setFormInit] = useState(false);
  const [manualMac, setManualMac] = useState("");
  const [manualName, setManualName] = useState("");

  // Quick-connect modal from scan results
  const [connectTarget, setConnectTarget] = useState(null);
  const [modalPassword, setModalPassword] = useState("");
  const [modalLockBssid, setModalLockBssid] = useState(false);

  useEffect(() => {
    if (!data) return;
    if (Array.isArray(data.last_scan) && data.last_scan.length && !networks.length) {
      setNetworks(data.last_scan);
    }
    if (!formInit && data.config) {
      setSsid(data.config.ssid || "");
      setSecurity(data.config.security || "auto");
      setBssid(data.config.bssid || "");
      setAutoFailover(data.config.auto_failover !== false);
      setBlockV6(data.config.block_cellular_ipv6 !== false);
      setIpv6Enabled(data.config.ipv6_enabled !== false);
      setFormInit(true);
    }
  }, [data, formInit, networks.length]);

  // Poll status smoothly while enabled (4s during connect, 10s steady). Zero polling when disabled.
  useEffect(() => {
    if (!data?.enabled) return;
    const ms = data.state === "connected" ? 10000 : 4000;
    const id = window.setInterval(() => {
      if (!op.busy && !scanning && document.visibilityState === "visible") {
        void resource.refresh();
      }
    }, ms);
    return () => window.clearInterval(id);
  }, [data?.enabled, data?.state, op.busy, scanning, resource]);

  async function runScan() {
    setScanning(true);
    try {
      const res = await api.request("/wifi-repeater/scan", { method: "POST" });
      const list = Array.isArray(res?.networks) ? res.networks : [];
      setNetworks(list);
      notify(`扫描完成，发现 ${list.length} 个附近 Wi-Fi`, false);
    } catch (err) {
      notify(err?.message || "扫描附近 Wi-Fi 失败", true);
    } finally {
      setScanning(false);
    }
  }

  async function applyConfig(payload, message) {
    await op.run(
      async () => {
        const next = await api.request("/wifi-repeater/config", {
          method: "POST",
          body: payload,
        });
        resource.setData(next);
        if (next?.config) {
          setSsid(next.config.ssid || "");
          setSecurity(next.config.security || "auto");
          setBssid(next.config.bssid || "");
          setAutoFailover(next.config.auto_failover !== false);
          setBlockV6(next.config.block_cellular_ipv6 !== false);
          setIpv6Enabled(next.config.ipv6_enabled !== false);
        }
        return next;
      },
      { write: true, message },
    );
  }

  async function handleConnectManual(e) {
    e?.preventDefault();
    const cleanSsid = ssid.trim();
    if (!cleanSsid) {
      notify("请先输入或扫描选择一个上游 Wi-Fi 名称（SSID）", true);
      return;
    }
    const payload = {
      enabled: true,
      ssid: cleanSsid,
      security,
      bssid: bssid.trim(),
      auto_failover: autoFailover,
      block_cellular_ipv6: blockV6,
      ipv6_enabled: ipv6Enabled,
    };
    if (security === "open") {
      payload.clear_password = true;
    } else if (password) {
      payload.password = password;
    }
    await applyConfig(payload, `已发起中继连接：${cleanSsid}`);
    setPassword("");
  }

  async function handleSavePolicyOnly() {
    await applyConfig(
      {
        auto_failover: autoFailover,
        block_cellular_ipv6: blockV6,
        ipv6_enabled: ipv6Enabled,
      },
      "已保存中继路由与防偷跑策略",
    );
  }

  async function handleDisconnect() {
    await op.run(
      async () => {
        const next = await api.request("/wifi-repeater/disconnect", {
          method: "POST",
        });
        resource.setData(next);
        return next;
      },
      { write: true, message: "已断开 Wi-Fi 中继，所有流量恢复原蜂窝网络" },
    );
  }

  async function handleDeleteSaved(targetSsid) {
    await op.run(
      async () => {
        const next = await api.request("/wifi-repeater/saved/delete", {
          method: "POST",
          body: { ssid: targetSsid },
        });
        resource.setData(next);
        return next;
      },
      { write: true, message: `已移除保存的网络：${targetSsid}` },
    );
  }

  function openConnectModal(net) {
    setConnectTarget(net);
    setModalPassword("");
    setModalLockBssid(false);
  }

  async function submitModalConnect(e) {
    e?.preventDefault();
    if (!connectTarget) return;
    const isOpen = connectTarget.security === "open";
    const saved = (data?.saved_networks ?? []).find(
      (n) => n.ssid === connectTarget.ssid,
    );
    if (!isOpen && !modalPassword && !saved?.has_password) {
      notify("请输入该 Wi-Fi 的密码", true);
      return;
    }
    const payload = {
      enabled: true,
      ssid: connectTarget.ssid,
      security: connectTarget.security || "auto",
      bssid: modalLockBssid ? connectTarget.bssid : "",
      auto_failover: autoFailover,
      block_cellular_ipv6: blockV6,
      ipv6_enabled: ipv6Enabled,
    };
    if (isOpen) {
      payload.clear_password = true;
    } else if (modalPassword) {
      payload.password = modalPassword;
    }
    const targetName = connectTarget.ssid;
    setConnectTarget(null);
    await applyConfig(payload, `正在中继连接到 ${targetName}…`);
  }

  const avail = Boolean(data?.available);
  const stateKey = data?.state || "disabled";
  const badgeMeta = STATE_META[stateKey] || STATE_META.disabled;
  const link = data?.link || {};
  const lease = data?.lease || null;
  const savedList = Array.isArray(data?.saved_networks) ? data.saved_networks : [];
  const routeMode =
    data?.config?.route_mode === "only_selected_repeater"
      ? "only_selected_repeater"
      : "all_except_cellular";
  const onlySelectedMode = routeMode === "only_selected_repeater";
  const splitClients = Array.isArray(data?.config?.split_clients)
    ? data.config.split_clients
    : [];
  const splitMap = new Map(
    splitClients.map((c) => [String(c.mac || "").toLowerCase(), c]),
  );
  const onlineClients = Array.isArray(stateRes.data?.clients?.list)
    ? stateRes.data.clients.list
    : [];
  const onlineMacSet = new Set(
    onlineClients.map((c) => String(c.mac || "").toLowerCase()).filter(Boolean),
  );
  const mergedClients = [
    ...onlineClients
      .filter((c) => normalizeMacInput(c.mac))
      .map((c) => {
        const mac = normalizeMacInput(c.mac);
        const saved = splitMap.get(mac);
        const wired = isClientWired(c);
        return {
          mac,
          name: saved?.name || c.name || c.hostname || "未命名设备",
          ip: c.ip || "—",
          online: true,
          wired,
          connText: clientConnLabel(c),
          inSplitList: Boolean(saved),
        };
      }),
    ...splitClients
      .filter((c) => !onlineMacSet.has(String(c.mac || "").toLowerCase()))
      .map((c) => ({
        mac: String(c.mac || "").toLowerCase(),
        name: c.name || "离线设备",
        ip: "—",
        online: false,
        wired: false,
        inSplitList: true,
      })),
  ];

  async function handleChangeRouteMode(nextMode) {
    if (!nextMode || nextMode === routeMode) return;
    await applyConfig(
      { route_mode: nextMode },
      nextMode === "only_selected_repeater"
        ? "已切换为「默认走蜂窝，仅指定设备走中继」模式"
        : "已切换为「默认走 Wi-Fi 中继，指定设备走蜂窝」模式",
    );
  }

  async function handleToggleClientSplit(client) {
    const mac = client.mac;
    const exists = splitMap.has(mac);
    const nextList = exists
      ? splitClients.filter((c) => String(c.mac || "").toLowerCase() !== mac)
      : [...splitClients, { mac, name: client.name || "" }];
    const targetLabel = onlySelectedMode
      ? exists
        ? "切回蜂窝网络"
        : "指定走 Wi-Fi 中继"
      : exists
        ? "切回 Wi-Fi 中继"
        : "指定走蜂窝网络";
    await applyConfig(
      { split_clients: nextList },
      `已将 ${client.name || mac} ${targetLabel}（新连接立即生效）`,
    );
  }

  async function handleAddManualSplit(e) {
    e?.preventDefault();
    const mac = normalizeMacInput(manualMac);
    if (!mac) {
      notify("请输入有效 MAC 地址（例如 aa:bb:cc:dd:ee:ff）", true);
      return;
    }
    const cleanName = manualName.trim().slice(0, 40);
    const exists = splitMap.has(mac);
    const nextList = exists
      ? splitClients.map((c) =>
          String(c.mac || "").toLowerCase() === mac
            ? { mac, name: cleanName || c.name || "" }
            : c,
        )
      : [...splitClients, { mac, name: cleanName }];
    await applyConfig(
      { split_clients: nextList },
      onlySelectedMode
        ? `已添加 ${cleanName || mac} 走 Wi-Fi 中继`
        : `已添加 ${cleanName || mac} 单独走蜂窝网络`,
    );
    setManualMac("");
    setManualName("");
  }

  const modalSaved = connectTarget
    ? savedList.find((n) => n.ssid === connectTarget.ssid)
    : null;

  return (
    <Stack>
      <LoadState resource={resource}>
        {data && !avail && (
          <Alert color="orange" variant="light" title="当前设备不支持 Wi-Fi 中继">
            需要无线驱动支持并发 STA 接口，并具备 <code>iw</code>、
            <code>wpa_supplicant</code> 与 <code>udhcpc</code> 工具。
          </Alert>
        )}

        {data?.subnet_conflict && (
          <Alert
            color="red"
            variant="light"
            icon={<AlertTriangle size={16} />}
            title="上游 Wi-Fi 与本机 LAN 网段冲突"
          >
            <Group justify="space-between" align="center" gap="sm" wrap="wrap">
              <Text size="xs" style={{ flex: 1 }}>
                {data.subnet_conflict}
              </Text>
              <Button
                size="compact-xs"
                variant="light"
                color="red"
                onClick={() => navigate("lan")}
              >
                前往修改 LAN 网段
              </Button>
            </Group>
          </Alert>
        )}

        {data?.last_error && (
          <Alert color="orange" variant="light" title="中继连接提示">
            <Text size="xs">{data.last_error}</Text>
          </Alert>
        )}

        {data?.failover_active && !data?.subnet_conflict && (
          <Alert color="blue" variant="light" py="xs">
            <Text size="xs">
              当前尚未获取到上游 Wi-Fi 有效路由，已自动保持原蜂窝网络出口（故障回切），后台持续重连{" "}
              <strong>{data?.config?.ssid || "目标网络"}</strong>。
            </Text>
          </Alert>
        )}

        <Panel
          title="运行状态"
          icon={Wifi}
          right={
            <Group gap="xs" wrap="nowrap">
              <Badge size="sm" variant="light" color={badgeMeta.color}>
                {badgeMeta.label}
              </Badge>
              <RefreshButton resource={resource} disabled={op.busy} />
            </Group>
          }
        >
          <Stack gap="md">
            <InfoGrid
              items={[
                [
                  "中继虚拟接口",
                  data?.iface
                    ? `${data.iface}${data?.phy ? ` (${data.phy})` : ""}`
                    : "—",
                ],
                [
                  "目标 / 已连 SSID",
                  link.connected && link.ssid
                    ? link.ssid
                    : data?.config?.ssid || "未配置",
                ],
                [
                  "频段与信道",
                  link.connected && link.freq_mhz
                    ? `${wifiBandLabel(link.band)} · CH ${link.channel ?? "—"} (${link.freq_mhz} MHz)`
                    : "—",
                ],
                [
                  "上游信号强度",
                  link.connected && link.signal_dbm != null
                    ? `${link.signal_dbm} dBm`
                    : "—",
                ],
                [
                  "协商速率 (TX / RX)",
                  link.connected && (link.tx_bitrate || link.rx_bitrate)
                    ? `${link.tx_bitrate || "—"} / ${link.rx_bitrate || "—"}`
                    : "—",
                ],
                [
                  "中继获取 IP",
                  lease?.ip ? `${lease.ip}/${lease.prefix}` : "—",
                ],
                [
                  "中继 IPv6 (NAT66)",
                  data?.ipv6_active && data?.ipv6?.addr
                    ? data.ipv6.addr
                    : data?.config?.ipv6_enabled === false
                      ? "已关闭"
                      : link?.connected
                        ? "上级未分配 IPv6"
                        : "—",
                ],
                ["上游网关", lease?.gateway || "—"],
                [
                  "上游 DNS",
                  lease?.dns?.length ? lease.dns.join(" / ") : "—",
                ],
                ["本机 LAN 网段", data?.lan_cidr || "192.168.0.0/24"],
                [
                  "出口路由状态",
                  data?.routing_active
                    ? onlySelectedMode
                      ? splitClients.length > 0
                        ? `仅指定 ${splitClients.length} 台设备走中继 · 其余走蜂窝`
                        : "已连上游（尚未指定走中继设备 · 全部走蜂窝）"
                      : splitClients.length > 0
                        ? `默认走中继 · ${splitClients.length} 台设备分流走蜂窝`
                        : "已接管局域网出口（Table 108）"
                    : data?.enabled
                      ? "等待上游就绪（蜂窝兜底）"
                      : "未接管（默认蜂窝出口）",
                ],
              ]}
            />

            {data?.enabled && (
              <Group gap="xs">
                <Button
                  size="xs"
                  variant="light"
                  color="red"
                  leftSection={<Unplug size={14} />}
                  loading={op.busy}
                  onClick={() => void handleDisconnect()}
                >
                  断开中继（切回蜂窝）
                </Button>
                <Button
                  size="xs"
                  variant="default"
                  leftSection={<RefreshCw size={14} />}
                  loading={op.busy}
                  onClick={() =>
                    void applyConfig(
                      { enabled: true, ssid: data?.config?.ssid || ssid },
                      "已重新发起上游 Wi-Fi 连接",
                    )
                  }
                >
                  重新连接
                </Button>
              </Group>
            )}
          </Stack>
        </Panel>

        <Panel
          title="扫描附近 Wi-Fi"
          icon={Search}
          right={
            <Button
              size="xs"
              variant="light"
              leftSection={<Search size={14} />}
              loading={scanning}
              disabled={!avail || op.busy}
              onClick={() => void runScan()}
            >
              {networks.length ? "重新扫描" : "扫描附近 Wi-Fi"}
            </Button>
          }
        >
          <Stack gap="sm">
            <Text size="xs" c="dimmed">
              使用独立虚拟 STA 接口扫描周边 2.4GHz / 5GHz 热点，扫描期间不影响本机热点在线。点击任意热点即可快速填入并连接。
            </Text>
            {networks.length === 0 ? (
              <Text size="xs" c="dimmed" ta="center" py="md">
                点击右上角「扫描附近 Wi-Fi」发现可中继的上游无线网络。
              </Text>
            ) : (
              <Table.ScrollContainer minWidth={560}>
                <Table striped highlightOnHover verticalSpacing="xs" fz="xs">
                  <Table.Thead>
                    <Table.Tr>
                      <Table.Th>Wi-Fi 名称 (SSID)</Table.Th>
                      <Table.Th>频段 / 信道</Table.Th>
                      <Table.Th>信号强度</Table.Th>
                      <Table.Th>加密方式</Table.Th>
                      <Table.Th ta="right">操作</Table.Th>
                    </Table.Tr>
                  </Table.Thead>
                  <Table.Tbody>
                    {networks.map((net) => {
                      const isCurrent =
                        data?.enabled &&
                        link.connected &&
                        link.ssid === net.ssid &&
                        (!link.bssid || link.bssid === net.bssid);
                      const isSaved = savedList.some((s) => s.ssid === net.ssid);
                      return (
                        <Table.Tr key={`${net.ssid}:${net.bssid}`}>
                          <Table.Td>
                            <Group gap={6} wrap="nowrap">
                              <Text size="xs" fw={600}>
                                {net.ssid}
                              </Text>
                              {isCurrent && (
                                <Badge size="xs" variant="light" color="teal">
                                  已连
                                </Badge>
                              )}
                              {!isCurrent && isSaved && (
                                <Badge size="xs" variant="light" color="gray">
                                  已记住
                                </Badge>
                              )}
                            </Group>
                            <Text fz={10} c="dimmed" ff="monospace">
                              {net.bssid}
                            </Text>
                          </Table.Td>
                          <Table.Td>
                            <Badge
                              size="xs"
                              variant="light"
                              color={net.band === "5G" ? "cyan" : "blue"}
                            >
                              {wifiBandLabel(net.band)} · CH {net.channel || "—"}
                            </Badge>
                          </Table.Td>
                          <Table.Td style={{ minWidth: 120 }}>
                            <Group gap={6} wrap="nowrap">
                              <Progress
                                value={signalPercent(net.signal_dbm)}
                                color={signalColor(net.signal_dbm)}
                                size="xs"
                                radius="xl"
                                style={{ flex: 1, minWidth: 48 }}
                              />
                              <Text
                                fz={11}
                                ff="monospace"
                                c="dimmed"
                                style={{ width: 52, textAlign: "right" }}
                              >
                                {net.signal_dbm} dBm
                              </Text>
                            </Group>
                          </Table.Td>
                          <Table.Td>
                            <Badge
                              size="xs"
                              variant="light"
                              color={net.security === "open" ? "gray" : "indigo"}
                              leftSection={
                                net.security === "open" ? (
                                  <LockOpen size={10} />
                                ) : (
                                  <Lock size={10} />
                                )
                              }
                            >
                              {net.security_label}
                            </Badge>
                          </Table.Td>
                          <Table.Td ta="right">
                            <Button
                              size="compact-xs"
                              variant={isCurrent ? "default" : "light"}
                              disabled={!avail || op.busy}
                              onClick={() => openConnectModal(net)}
                            >
                              {isCurrent ? "重连" : "连接"}
                            </Button>
                          </Table.Td>
                        </Table.Tr>
                      );
                    })}
                  </Table.Tbody>
                </Table>
              </Table.ScrollContainer>
            )}
          </Stack>
        </Panel>

        <Panel
          title="分流策略"
          icon={GitBranch}
          right={
            <Group gap="xs" wrap="nowrap">
              <Badge
                size="sm"
                variant="light"
                color={splitClients.length > 0 ? "cyan" : "gray"}
              >
                {onlySelectedMode
                  ? `${splitClients.length} 台走中继`
                  : `${splitClients.length} 台走蜂窝`}
              </Badge>
              <Button
                size="compact-xs"
                variant="default"
                leftSection={<RefreshCw size={12} />}
                loading={stateRes.loading}
                onClick={() => void stateRes.refresh()}
                style={{ flexShrink: 0 }}
              >
                刷新
              </Button>
            </Group>
          }
        >
          <Stack gap="md">
            <SegmentedControl
              fullWidth
              size="xs"
              data={ROUTE_MODE_OPTIONS}
              value={routeMode}
              disabled={!avail || op.busy}
              onChange={(v) => void handleChangeRouteMode(v)}
            />

            <Text size="xs" c="dimmed">
              {onlySelectedMode
                ? "当前为「仅指定设备走中继」：未选中的设备（以及路由器本身）默认走蜂窝网络，勾选的设备在中继连通后自动走上级 Wi-Fi，其蜂窝 IPv6 也会按上方开关独立阻断防偷跑。"
                : "当前为「默认走 Wi-Fi 中继」：所有接入设备默认走上级 Wi-Fi，下方勾选「切到蜂窝」的设备将直接走本机蜂窝网络出口（同时保留蜂窝 IPv6，不受中继 IPv6 阻断影响）。"}
            </Text>

            {mergedClients.length === 0 ? (
              <Text size="xs" c="dimmed" ta="center" py="sm">
                当前暂无在线设备，可在下方手动输入 MAC 地址提前配置分流规则。
              </Text>
            ) : (
              <Table.ScrollContainer minWidth={540}>
                <Table striped highlightOnHover verticalSpacing="xs" fz="xs">
                  <Table.Thead>
                    <Table.Tr>
                      <Table.Th>设备名称 / MAC</Table.Th>
                      <Table.Th>IP / 状态</Table.Th>
                      <Table.Th>当前出口</Table.Th>
                      <Table.Th ta="right">分流操作</Table.Th>
                    </Table.Tr>
                  </Table.Thead>
                  <Table.Tbody>
                    {mergedClients.map((client) => {
                      const goesCellular = onlySelectedMode
                        ? !client.inSplitList
                        : client.inSplitList;
                      return (
                        <Table.Tr key={client.mac}>
                          <Table.Td>
                            <Group gap={6} wrap="nowrap">
                              <Text size="xs" fw={600}>
                                {client.name}
                              </Text>
                              {client.online ? (
                                <Badge
                                  size="xs"
                                  variant="light"
                                  color={client.wired ? "indigo" : "teal"}
                                >
                                  {client.connText || (client.wired ? "USB 有线" : "Wi-Fi")}
                                </Badge>
                              ) : (
                                <Badge size="xs" variant="light" color="gray">
                                  离线
                                </Badge>
                              )}
                            </Group>
                            <Text fz={10} c="dimmed" ff="monospace">
                              {client.mac}
                            </Text>
                          </Table.Td>
                          <Table.Td>
                            <Text size="xs" ff="monospace">
                              {client.ip}
                            </Text>
                          </Table.Td>
                          <Table.Td>
                            <Badge
                              size="xs"
                              variant="light"
                              color={goesCellular ? "blue" : "teal"}
                            >
                              {goesCellular ? "蜂窝网络" : "Wi-Fi 中继"}
                            </Badge>
                          </Table.Td>
                          <Table.Td ta="right">
                            <Button
                              size="compact-xs"
                              variant={client.inSplitList ? "light" : "default"}
                              color={
                                client.inSplitList
                                  ? onlySelectedMode
                                    ? "teal"
                                    : "blue"
                                  : undefined
                              }
                              disabled={!avail || op.busy}
                              onClick={() => void handleToggleClientSplit(client)}
                            >
                              {goesCellular ? "切到中继" : "切到蜂窝"}
                            </Button>
                          </Table.Td>
                        </Table.Tr>
                      );
                    })}
                  </Table.Tbody>
                </Table>
              </Table.ScrollContainer>
            )}

            <form onSubmit={handleAddManualSplit}>
              <Group align="flex-end" gap="xs" wrap="wrap">
                <TextInput
                  size="xs"
                  label="手动添加设备 MAC"
                  placeholder="例如 aa:bb:cc:dd:ee:ff"
                  value={manualMac}
                  disabled={!avail || op.busy}
                  onChange={(e) => setManualMac(e.currentTarget.value)}
                  style={{ flex: "1 1 180px" }}
                />
                <TextInput
                  size="xs"
                  label="备注名称（可选）"
                  placeholder="例如 工作手机 / 下载机"
                  value={manualName}
                  disabled={!avail || op.busy}
                  onChange={(e) => setManualName(e.currentTarget.value)}
                  style={{ flex: "1 1 160px" }}
                />
                <Button
                  size="xs"
                  type="submit"
                  variant="light"
                  leftSection={<Plus size={14} />}
                  disabled={!avail || op.busy || !manualMac.trim()}
                >
                  {onlySelectedMode ? "加入中继名单" : "加入蜂窝名单"}
                </Button>
              </Group>
            </form>

            <Text size="xs" c="dimmed">
              提示：切换后新连接立即生效，广告过滤继续共用本机 DNS 生效；手机连接热点时若开启了「随机 MAC」，建议改为「使用设备 MAC」以免重连后失效。
            </Text>
          </Stack>
        </Panel>

        <Panel title="手动连接与中继策略" icon={Settings2}>
          <form onSubmit={handleConnectManual}>
            <Stack gap="md">
              <SimpleGrid cols={{ base: 1, sm: 2 }} spacing="md">
                <TextInput
                  label="上游 Wi-Fi 名称 (SSID)"
                  placeholder="输入热点名称（支持隐藏网络）"
                  value={ssid}
                  disabled={!avail || op.busy}
                  onChange={(e) => setSsid(e.currentTarget.value)}
                />
                <Select
                  label="安全加密方式"
                  data={SECURITY_OPTIONS}
                  value={security}
                  disabled={!avail || op.busy}
                  onChange={(v) => setSecurity(v || "auto")}
                />
                {security !== "open" && (
                  <PasswordInput
                    label="Wi-Fi 密码"
                    placeholder={
                      data?.config?.has_password && ssid === data?.config?.ssid
                        ? "已保存密码，留空则继续沿用"
                        : "输入 8~63 位 Wi-Fi 密码"
                    }
                    value={password}
                    disabled={!avail || op.busy}
                    onChange={(e) => setPassword(e.currentTarget.value)}
                  />
                )}
                <TextInput
                  label="锁定上级 BSSID（可选）"
                  placeholder="留空自动选最强节点，如 aa:bb:cc:dd:ee:ff"
                  value={bssid}
                  disabled={!avail || op.busy}
                  onChange={(e) => setBssid(e.currentTarget.value)}
                />
              </SimpleGrid>

              <Stack gap="xs">
                <Switch
                  label="上游断线自动回切蜂窝网络"
                  description="当上游 Wi-Fi 失联或未获取到 IP 时自动撤回策略路由，让局域网立即无缝切回蜂窝网络，上游恢复后再自动接回。"
                  checked={autoFailover}
                  disabled={!avail || op.busy}
                  onChange={(e) => setAutoFailover(e.currentTarget.checked)}
                />
                <Switch
                  label="启用中继 IPv6（NAT66）"
                  description="当上级 Wi-Fi 支持 IPv6 时，自动获取上级公网 IPv6 并通过 NAT66 为中继设备提供上级 IPv6（指定走蜂窝的设备仍走蜂窝 IPv6）。"
                  checked={ipv6Enabled}
                  disabled={!avail || op.busy}
                  onChange={(e) => setIpv6Enabled(e.currentTarget.checked)}
                />
                <Switch
                  label="中继生效期间阻断蜂窝 IPv6（防止偷跑流量）"
                  description="阻断走中继的设备经由蜂窝网卡转发 IPv6，避免上级无 IPv6 或波动时偷跑 SIM 卡流量。"
                  checked={blockV6}
                  disabled={!avail || op.busy}
                  onChange={(e) => setBlockV6(e.currentTarget.checked)}
                />
              </Stack>

              <Group justify="flex-end" gap="xs">
                <Button
                  size="xs"
                  variant="default"
                  disabled={!avail || op.busy}
                  onClick={() => void handleSavePolicyOnly()}
                >
                  仅保存策略
                </Button>
                <Button
                  size="xs"
                  type="submit"
                  leftSection={<PlugZap size={14} />}
                  loading={op.busy}
                  disabled={!avail || !ssid.trim()}
                >
                  {data?.enabled ? "应用并连接中继" : "开启 Wi-Fi 中继"}
                </Button>
              </Group>
            </Stack>
          </form>
        </Panel>

        {savedList.length > 0 && (
          <Panel title={`已保存的上游 Wi-Fi（${savedList.length}）`} icon={Wifi}>
            <Table.ScrollContainer minWidth={420}>
              <Table striped highlightOnHover verticalSpacing="xs" fz="xs">
                <Table.Thead>
                  <Table.Tr>
                    <Table.Th>SSID</Table.Th>
                    <Table.Th>加密方式</Table.Th>
                    <Table.Th>密码</Table.Th>
                    <Table.Th ta="right">操作</Table.Th>
                  </Table.Tr>
                </Table.Thead>
                <Table.Tbody>
                  {savedList.map((item) => {
                    const active =
                      data?.enabled && data?.config?.ssid === item.ssid;
                    return (
                      <Table.Tr key={item.ssid}>
                        <Table.Td>
                          <Group gap={6} wrap="nowrap">
                            <Text size="xs" fw={600}>
                              {item.ssid}
                            </Text>
                            {active && (
                              <Badge size="xs" variant="light" color="teal">
                                当前目标
                              </Badge>
                            )}
                          </Group>
                        </Table.Td>
                        <Table.Td>{item.security.toUpperCase()}</Table.Td>
                        <Table.Td>
                          {item.has_password ? "已保存" : "无密码"}
                        </Table.Td>
                        <Table.Td ta="right">
                          <Group gap={4} justify="flex-end" wrap="nowrap">
                            <Button
                              size="compact-xs"
                              variant="light"
                              disabled={!avail || op.busy}
                              onClick={() =>
                                void applyConfig(
                                  {
                                    enabled: true,
                                    ssid: item.ssid,
                                    security: item.security,
                                    bssid: item.bssid,
                                    auto_failover: autoFailover,
                                    block_cellular_ipv6: blockV6,
                                    ipv6_enabled: ipv6Enabled,
                                  },
                                  `正在切换到已保存网络：${item.ssid}`,
                                )
                              }
                            >
                              连接
                            </Button>
                            <Tooltip label="删除记录">
                              <ActionIcon
                                size="sm"
                                variant="subtle"
                                color="red"
                                disabled={op.busy}
                                onClick={() => void handleDeleteSaved(item.ssid)}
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
          </Panel>
        )}
      </LoadState>

      <Modal
        opened={Boolean(connectTarget)}
        onClose={() => setConnectTarget(null)}
        title={
          connectTarget ? `中继连接到「${connectTarget.ssid}」` : "连接上游 Wi-Fi"
        }
        centered
      >
        {connectTarget && (
          <form onSubmit={submitModalConnect}>
            <Stack gap="md">
              <Group gap="xs">
                <Badge
                  size="xs"
                  variant="light"
                  color={connectTarget.band === "5G" ? "cyan" : "blue"}
                >
                  {wifiBandLabel(connectTarget.band)} · CH {connectTarget.channel || "—"}
                </Badge>
                <Badge size="xs" variant="light">
                  {connectTarget.signal_dbm} dBm
                </Badge>
                <Badge size="xs" variant="light" color="indigo">
                  {connectTarget.security_label}
                </Badge>
              </Group>

              {connectTarget.security !== "open" ? (
                <PasswordInput
                  label="Wi-Fi 密码"
                  placeholder={
                    modalSaved?.has_password
                      ? "已记住该热点密码，留空即可直接连接"
                      : "请输入该热点的无线密码"
                  }
                  value={modalPassword}
                  onChange={(e) => setModalPassword(e.currentTarget.value)}
                  data-autofocus
                />
              ) : (
                <Text size="xs" c="dimmed">
                  该热点为开放网络，无需密码即可直接中继连接。
                </Text>
              )}

              <Switch
                size="xs"
                label={`锁定此节点 BSSID (${connectTarget.bssid})`}
                checked={modalLockBssid}
                onChange={(e) => setModalLockBssid(e.currentTarget.checked)}
              />

              <Group justify="flex-end" gap="xs">
                <Button
                  size="xs"
                  variant="default"
                  onClick={() => setConnectTarget(null)}
                >
                  取消
                </Button>
                <Button
                  size="xs"
                  type="submit"
                  leftSection={<PlugZap size={14} />}
                  loading={op.busy}
                >
                  立即连接
                </Button>
              </Group>
            </Stack>
          </form>
        )}
      </Modal>
    </Stack>
  );
}
