import React, { useEffect, useState } from "react";
import {
  Alert,
  Badge,
  Box,
  Button,
  Group,
  SimpleGrid,
  Slider,
  Stack,
  Switch,
  Table,
  Text,
} from "@mantine/core";
import { Shield, Usb, Zap } from "lucide-react";
import { useOperation, usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { InfoGrid, Panel, notify } from "./ui.jsx";

const THRESHOLD_PRESETS = [
  { label: "不限制 (0%)", value: 0 },
  { label: "20%", value: 20 },
  { label: "30%", value: 30 },
  { label: "50%", value: 50 },
  { label: "80%", value: 80 },
  { label: "禁止输出 (100%)", value: 100 },
];

function fmtVolt(mv) {
  if (mv == null || !Number.isFinite(mv)) return "—";
  if (mv === 0) return "0 V（已保护停止）";
  return `${(mv / 1000).toFixed(mv % 1000 === 0 ? 0 : 1)} V`;
}

function fmtAmp(ma) {
  if (ma == null || !Number.isFinite(ma)) return "—";
  if (ma === 0) return "0 A（已保护停止）";
  return `${(ma / 1000).toFixed(ma % 1000 === 0 ? 0 : 1)} A`;
}

export function PowerbankPage() {
  const api = usePageApi();
  const op = useOperation();
  const resource = useResource(() => api.request("/powerbank"), []);
  const data = resource.data;

  const [threshold, setThreshold] = useState(0);
  const [restoreOnBoot, setRestoreOnBoot] = useState(true);
  const [dirty, setDirty] = useState(false);

  useEffect(() => {
    if (!data || dirty) return;
    setThreshold(Number(data.pb_threshold ?? 0));
    setRestoreOnBoot(data.restore_on_boot !== false);
  }, [data, dirty]);

  // Light 6-second live refresh while user is viewing USB-A status.
  useEffect(() => {
    const id = window.setInterval(() => {
      if (!op.busy && document.visibilityState === "visible") {
        void resource.refresh();
      }
    }, 6000);
    return () => window.clearInterval(id);
  }, [op.busy, resource]);

  async function applyPatch(payload, successMsg) {
    await op.run(
      async () => {
        const next = await api.request("/powerbank/config", {
          method: "POST",
          body: payload,
        });
        resource.setData(next);
        return next;
      },
      { write: true, message: successMsg },
    );
  }

  async function toggleLowCurrent(checked) {
    await applyPatch(
      { force_always_on: checked },
      checked
        ? "已开启 USB-A 小电流常开模式（绕过 50 mA 轻载自动断电）"
        : "已关闭小电流模式（恢复轻载自动休眠省电）",
    );
  }

  async function savePolicy() {
    await applyPatch(
      { pb_threshold: threshold, restore_on_boot: restoreOnBoot },
      threshold >= 100
        ? "已设置低电量保护阈值为 100%（禁止 USB-A 对外放电）"
        : threshold === 0
          ? "已保存：USB-A 放电不设低电量截止阈值"
          : `已保存：机身电量低于 ${threshold}% 时自动停止 USB-A 对外供电`,
    );
    setDirty(false);
  }

  const avail = Boolean(data?.available);
  const policy = data?.policy ?? {};
  const thermal = data?.thermal ?? {};
  const axes = Array.isArray(policy.axes) ? policy.axes : [];
  const ufpMask = Number(data?.ufp_protocol_support ?? 0);

  return (
    <Stack>
      <LoadState resource={resource}>
        {data && !avail && (
          <Alert color="orange" variant="light" title="当前设备不支持 USB-A 供电管理">
            未检测到 U50 Pro（MU5120）的 <code>powerbank_zte</code> / Silergy SY6991
            供电控制节点。
          </Alert>
        )}

        <Panel
          title="USB-A 对外供电状态（U50 Pro）"
          icon={Usb}
          right={
            <Group gap="xs" wrap="nowrap">
              {data && (
                <>
                  <Badge
                    size="sm"
                    variant="light"
                    color={data.present ? "cyan" : "gray"}
                  >
                    {data.present ? "已接入设备" : "未接入设备"}
                  </Badge>
                  <Badge
                    size="sm"
                    variant="light"
                    color={data.online ? "teal" : "gray"}
                  >
                    {data.online ? "正在对外放电" : "供电待机"}
                  </Badge>
                </>
              )}
              <RefreshButton resource={resource} disabled={op.busy} />
            </Group>
          }
        >
          <Stack gap="md">
            <Alert color="blue" variant="light" py="xs">
              <Text size="xs">
                U50 Pro 的 USB-A 母口由独立移动电源芯片{" "}
                <strong>{data?.chip || "Silergy SY6991"}</strong> 控制，支持最高{" "}
                <strong>12V / 2.5A</strong> 快充协议对外放电；该接口无 SoC USB
                数据线（外接 USB 网卡/U盘请使用 USB-C 口）。
              </Text>
            </Alert>

            <InfoGrid
              items={[
                ["USB-A 设备接入", data?.present ? "已检测到负载接入" : "未接入"],
                ["对外放电状态", data?.online ? "正在供电输出" : "未输出 / 待机"],
                ["当前允许最高电压", fmtVolt(policy.effective_vlim_mv)],
                ["当前允许最高电流", fmtAmp(policy.effective_ilim_ma)],
                [
                  "快充协议握手",
                  ufpMask > 0
                    ? `已启用（全协议 0x${ufpMask.toString(16).toUpperCase()}）`
                    : "仅标准 5V",
                ],
                [
                  "轻载自动断电门限",
                  data?.force_always_on
                    ? "已绕过（小电流常开）"
                    : `${data?.lightload_threshold_ma ?? 50} mA`,
                ],
                [
                  "当前机身电量",
                  policy.soc != null ? `${policy.soc}%` : "—",
                ],
                [
                  "电池 / 环境温度",
                  policy.bat_temp != null || policy.ambient_temp != null
                    ? `${policy.bat_temp ?? "—"} ℃ / ${policy.ambient_temp ?? "—"} ℃`
                    : "—",
                ],
                [
                  "120 秒平均功率",
                  thermal.batt_power_avg_mw != null
                    ? `${(thermal.batt_power_avg_mw / 1000).toFixed(2)} W`
                    : "—",
                ],
                [
                  "硬件安全温区",
                  thermal.min_work_temp != null && thermal.max_work_temp != null
                    ? `${thermal.min_work_temp} ℃ ~ ${thermal.max_work_temp} ℃`
                    : "0 ℃ ~ 58 ℃",
                ],
              ]}
            />
          </Stack>
        </Panel>

        <Panel title="供电模式与低电量保护" icon={Zap}>
          <Stack gap="lg">
            <Box className="glass-subbox" p="md">
              <Group justify="space-between" align="center" gap="md" wrap="wrap">
                <Box style={{ flex: 1, minWidth: 220 }}>
                  <Group gap="xs" mb={4}>
                    <Text fw={600} size="sm">
                      小电流模式（常开防休眠）
                    </Text>
                    <Badge
                      size="xs"
                      variant="light"
                      color={data?.force_always_on ? "teal" : "gray"}
                    >
                      {data?.force_always_on ? "已开启" : "已关闭"}
                    </Badge>
                  </Group>
                  <Text size="xs" c="dimmed">
                    默认当输出电流低于 50 mA 时，SY6991 会自动休眠断电以省电。开启后将强制保持
                    USB-A 供电常开，适合给蓝牙耳机、智能手表、手环、USB 小夜灯或小风扇供电。
                  </Text>
                </Box>
                <Switch
                  size="md"
                  checked={Boolean(data?.force_always_on)}
                  disabled={!avail || op.busy}
                  onChange={(e) => void toggleLowCurrent(e.currentTarget.checked)}
                />
              </Group>
            </Box>

            <Box className="glass-subbox" p="md">
              <Stack gap="sm">
                <Group justify="space-between" align="center">
                  <Text fw={600} size="sm">
                    低电量停止对外放电保护阈值
                  </Text>
                  <Badge
                    size="sm"
                    variant="light"
                    color={
                      threshold >= 100
                        ? "red"
                        : threshold > 0
                          ? "brand"
                          : "gray"
                    }
                  >
                    {threshold >= 100
                      ? "100%（禁止对外放电）"
                      : threshold === 0
                        ? "0%（不限制）"
                        : `低于 ${threshold}% 自动停充`}
                  </Badge>
                </Group>
                <Text size="xs" c="dimmed">
                  当机身电量低于设定百分比时自动切断 USB-A 对外供电，防止把随身 Wi-Fi
                  电量放空导致断网；设为 100% 可完全禁止 USB-A 对外放电。
                </Text>

                <Box px={4} pt={4} pb={2}>
                  <Slider
                    min={0}
                    max={100}
                    step={5}
                    value={threshold}
                    disabled={!avail || op.busy}
                    onChange={(v) => {
                      setThreshold(v);
                      setDirty(true);
                    }}
                    marks={[
                      { value: 0, label: "0%" },
                      { value: 20, label: "20%" },
                      { value: 50, label: "50%" },
                      { value: 80, label: "80%" },
                      { value: 100, label: "100%" },
                    ]}
                  />
                </Box>

                <Group gap="xs" mt="sm" wrap="wrap">
                  {THRESHOLD_PRESETS.map((p) => (
                    <Button
                      key={p.value}
                      size="compact-xs"
                      variant={threshold === p.value ? "light" : "default"}
                      color={p.value === 100 ? "red" : "brand"}
                      disabled={!avail || op.busy}
                      onClick={() => {
                        setThreshold(p.value);
                        setDirty(true);
                      }}
                    >
                      {p.label}
                    </Button>
                  ))}
                </Group>

                <Switch
                  mt="xs"
                  size="sm"
                  label="开机 / 服务重启时自动恢复 USB-A 设置"
                  description="持久化保存小电流模式与低电量保护阈值，避免设备重启后被原厂重置为默认值。"
                  checked={restoreOnBoot}
                  disabled={!avail || op.busy}
                  onChange={(e) => {
                    setRestoreOnBoot(e.currentTarget.checked);
                    setDirty(true);
                  }}
                />

                <Group justify="flex-end" mt="xs">
                  <Button
                    size="xs"
                    variant="default"
                    disabled={!dirty || op.busy}
                    onClick={() => {
                      setThreshold(Number(data?.pb_threshold ?? 0));
                      setRestoreOnBoot(data?.restore_on_boot !== false);
                      setDirty(false);
                      notify("已还原未保存的修改", false);
                    }}
                  >
                    取消修改
                  </Button>
                  <Button
                    size="xs"
                    loading={op.busy}
                    disabled={!avail || !dirty}
                    onClick={() => void savePolicy()}
                  >
                    保存保护参数
                  </Button>
                </Group>
              </Stack>
            </Box>
          </Stack>
        </Panel>

        {axes.length > 0 && (
          <Panel
            title="SY6991 四维硬件安全策略（实时）"
            icon={Shield}
            collapsible
            defaultOpen={false}
            right={
              <Badge
                size="xs"
                variant="light"
                color={policy.top_vote_alive ? "teal" : "gray"}
              >
                {policy.top_vote_alive ? "硬件已使能" : "待机未触发"}
              </Badge>
            }
          >
            <Stack gap="md">
              <Text size="xs" c="dimmed">
                以下数据直接读取自内核{" "}
                <code>/sys/class/power_supply/powerbank_zte/policy</code>
                ，芯片同时取四组保护策略的最小电流与电压上限以保证安全。
              </Text>
              <SimpleGrid cols={{ base: 1, lg: 2 }} spacing="md">
                {axes.map((axis) => (
                  <Box key={axis.key} className="glass-subbox" p="sm">
                    <Group justify="space-between" mb="xs">
                      <Text fw={600} size="xs">
                        {axis.label}
                      </Text>
                      <Badge size="xs" variant="light">
                        当前上限 {fmtVolt(axis.active_vlim_mv)} ·{" "}
                        {fmtAmp(axis.active_ilim_ma)}
                      </Badge>
                    </Group>
                    <Table striped fz="xs" verticalSpacing={4}>
                      <Table.Thead>
                        <Table.Tr>
                          <Table.Th>区间 ({axis.unit})</Table.Th>
                          <Table.Th ta="right">限压</Table.Th>
                          <Table.Th ta="right">限流</Table.Th>
                          <Table.Th ta="right">状态</Table.Th>
                        </Table.Tr>
                      </Table.Thead>
                      <Table.Tbody>
                        {axis.ranges.map((r, idx) => {
                          const active = axis.active_index === idx;
                          return (
                            <Table.Tr
                              key={idx}
                              bg={
                                active
                                  ? "var(--mantine-color-brand-light)"
                                  : undefined
                              }
                            >
                              <Table.Td ff="monospace">
                                {r.min} ~ {r.max}
                              </Table.Td>
                              <Table.Td ta="right">{fmtVolt(r.vlim_mv)}</Table.Td>
                              <Table.Td ta="right">{fmtAmp(r.ilim_ma)}</Table.Td>
                              <Table.Td ta="right">
                                {active ? (
                                  <Badge size="xs" variant="filled">
                                    当前
                                  </Badge>
                                ) : (
                                  "—"
                                )}
                              </Table.Td>
                            </Table.Tr>
                          );
                        })}
                      </Table.Tbody>
                    </Table>
                  </Box>
                ))}
              </SimpleGrid>
            </Stack>
          </Panel>
        )}
      </LoadState>
    </Stack>
  );
}
