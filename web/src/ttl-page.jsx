import React, { useEffect, useState } from "react";
import {
  Alert,
  Badge,
  Button,
  Group,
  NumberInput,
  Select,
  Stack,
  Switch,
  Text,
} from "@mantine/core";
import { Gauge, SlidersHorizontal } from "lucide-react";
import { useOperation, usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { InfoGrid, Panel } from "./ui.jsx";

export function TtlPage() {
  const api = usePageApi();
  const op = useOperation();
  const resource = useResource(() => api.request("/ttl"), []);
  const d = resource.data;

  const [enabled, setEnabled] = useState(false);
  const [value, setValue] = useState(64);
  const [disableOffload, setDisableOffload] = useState(false);
  const [cc, setCc] = useState("default");

  useEffect(() => {
    if (!d) return;
    setEnabled(Boolean(d.enabled));
    setValue(Number(d.value) || 64);
    setDisableOffload(Boolean(d.disable_offload));
    setCc(d.tcp_congestion?.selected || "default");
  }, [d]);

  async function save(patch = {}) {
    const payload = {
      enabled: patch.enabled ?? enabled,
      value: Math.max(1, Math.min(255, Number(patch.value ?? value) || 64)),
      disable_offload: patch.disable_offload ?? disableOffload,
      tcp_congestion: patch.tcp_congestion ?? cc,
    };
    await op.run(
      async () => {
        const next = await api.request("/ttl", {
          method: "POST",
          body: payload,
        });
        resource.setData(next);
      },
      { write: true, message: "蜂窝 TTL 与网络性能设置已保存并应用" },
    );
  }

  const tcp = d?.tcp_congestion ?? {};
  const ccOptions = [
    {
      value: "default",
      label: `系统默认${tcp.boot_default ? ` (${tcp.boot_default})` : ""}`,
    },
    ...(tcp.available ?? []).map((alg) => ({
      value: alg,
      label: alg.toUpperCase(),
    })),
  ];

  return (
    <Stack>
      <LoadState resource={resource}>
        <Panel
          title="蜂窝出口 TTL / IPv6 跳数限制"
          icon={SlidersHorizontal}
          right={
            <Group gap="xs">
              <Badge
                color={d?.enabled ? (d?.active_v4 || d?.active_v6 ? "teal" : "yellow") : "gray"}
                variant="light"
              >
                {d?.enabled ? `固定为 ${d.value}` : "保持默认"}
              </Badge>
              <RefreshButton resource={resource} disabled={op.busy} />
            </Group>
          }
        >
          <Stack gap="sm">
            {d && !d.supported && (
              <Alert color="yellow" variant="light">
                当前内核未启用 iptables TTL / ip6tables HL 目标，无法修改出口 TTL。
              </Alert>
            )}
            {d?.last_error && (
              <Alert color="red" variant="light">
                {d.last_error}
              </Alert>
            )}
            <Text size="xs" c="dimmed">
              通过内核 <Text span fw={600}>mangle POSTROUTING</Text> 仅修改蜂窝出口（
              {d?.iface_pattern || "rmnet_data+"}）的 IPv4 TTL 与 IPv6 Hop Limit，不影响
              Wi-Fi / USB 局域网与 Wi-Fi 中继。设置开机自动恢复。
            </Text>
            <InfoGrid
              items={[
                [
                  "IPv4 TTL 规则",
                  d?.supported_v4 ? (d?.active_v4 ? "已生效" : "未启用") : "不支持",
                ],
                [
                  "IPv6 HL 规则",
                  d?.supported_v6 ? (d?.active_v6 ? "已生效" : "未启用") : "不支持",
                ],
                [
                  "硬件卸载状态",
                  d?.offload_paused ? "已由 TTL 临时暂停（关闭自动恢复）" : "正常启用",
                ],
              ]}
            />
            <Switch
              label="启用蜂窝出口 TTL / 跳数固定"
              checked={enabled}
              disabled={op.busy || !d?.supported}
              onChange={(e) => setEnabled(e.currentTarget.checked)}
            />
            <Group gap="xs" wrap="wrap">
              {[64, 65, 128].map((preset) => (
                <Button
                  key={preset}
                  size="xs"
                  variant={enabled && value === preset ? "filled" : "light"}
                  disabled={op.busy || !d?.supported}
                  onClick={() => {
                    setEnabled(true);
                    setValue(preset);
                    void save({ enabled: true, value: preset });
                  }}
                >
                  设为 {preset}
                </Button>
              ))}
              <Button
                size="xs"
                variant="default"
                disabled={op.busy || !d?.enabled}
                onClick={() => {
                  setEnabled(false);
                  void save({ enabled: false });
                }}
              >
                关闭 TTL
              </Button>
            </Group>
            <NumberInput
              label="自定义 TTL / 跳数（1–255）"
              min={1}
              max={255}
              value={value}
              disabled={op.busy || !d?.supported}
              onChange={(v) => setValue(Number(v) || 64)}
              maw={220}
            />
            {d?.offload_toggle_supported && (
              <Switch
                label="启用 TTL 时暂停高通 IPA / SFE 硬件卸载"
                description="高通 IPA 直通流量会绕过 mangle 表；勾选后可确保全部蜂窝包改写 TTL（高速下载 CPU 占用会升高），关闭 TTL 时自动恢复 IPA。"
                checked={disableOffload}
                disabled={op.busy || !d?.supported}
                onChange={(e) => setDisableOffload(e.currentTarget.checked)}
              />
            )}
            <Group>
              <Button
                loading={op.busy}
                disabled={!d?.supported}
                onClick={() => void save()}
              >
                保存并应用 TTL
              </Button>
            </Group>
          </Stack>
        </Panel>

        <Panel title="网络性能优化（TCP 拥塞控制）" icon={Gauge}>
          <Stack gap="sm">
            <InfoGrid
              items={[
                ["当前拥塞控制", tcp.current || "—"],
                ["默认队列算法", tcp.default_qdisc || "—"],
                ["可用算法", (tcp.available ?? []).join(" / ") || "—"],
              ]}
            />
            <Select
              label="TCP 拥塞控制算法"
              description="主要影响设备自身新建的 TCP 连接（如中继、测速、代理转发）；重启后自动应用。"
              value={cc}
              data={ccOptions}
              disabled={op.busy || !tcp.supported}
              onChange={(v) => setCc(v || "default")}
              maw={280}
            />
            <Group>
              <Button
                variant="light"
                loading={op.busy}
                disabled={!tcp.supported}
                onClick={() => void save({ tcp_congestion: cc })}
              >
                保存网络性能设置
              </Button>
            </Group>
          </Stack>
        </Panel>
      </LoadState>
    </Stack>
  );
}
