import React, { useEffect, useState } from "react";
import {
  Alert,
  Badge,
  Button,
  Group,
  NumberInput,
  Select,
  SimpleGrid,
  Stack,
  Switch,
  Table,
  Text,
} from "@mantine/core";
import { Cpu, RotateCcw, Thermometer } from "lucide-react";
import { useOperation, usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { InfoGrid, Panel, useServices } from "./ui.jsx";

function fmtMhz(khz) {
  if (khz == null) return "—";
  return `${(Number(khz) / 1000).toFixed(0)} MHz`;
}

export function CpuPage() {
  const api = usePageApi();
  const { ask } = useServices();
  const op = useOperation();
  const resource = useResource(() => api.request("/cpu-tune"), []);
  const d = resource.data;

  const [policyForm, setPolicyForm] = useState({});
  const [coreForm, setCoreForm] = useState({});
  const [persist, setPersist] = useState(false);
  const [dirty, setDirty] = useState(false);

  function syncFromData(next) {
    if (!next) return;
    const pf = {};
    for (const p of next.policies ?? []) {
      pf[p.id] = {
        governor: p.governor || "",
        min_khz: p.min_khz ?? p.hw_min_khz ?? 0,
        max_khz: p.max_khz ?? p.hw_max_khz ?? 0,
      };
    }
    const cf = {};
    for (const c of next.cores ?? []) {
      cf[c.id] = Boolean(c.online);
    }
    setPolicyForm(pf);
    setCoreForm(cf);
    setPersist(Boolean(next.persist));
    setDirty(false);
  }

  useEffect(() => {
    if (d && !dirty) syncFromData(d);
  }, [d]);

  // Live 2s polling for frequency and thermal sensors without overwriting user edits
  useEffect(() => {
    const timer = setInterval(() => {
      if (op.busy || document.hidden) return;
      api
        .request("/cpu-tune")
        .then((fresh) => {
          resource.setData(fresh);
        })
        .catch(() => {});
    }, 2500);
    return () => clearInterval(timer);
  }, [op.busy]);

  async function applySettings() {
    if (
      !(await ask({
        title: "应用 CPU 设置？",
        body: (
          <Text size="sm">
            频率与调速策略会立即生效。拉高最低频率可能增加功耗和发热，降低最高频率可能影响极限吞吐。
          </Text>
        ),
        confirm: "确认应用",
      }))
    ) {
      return;
    }
    const policies = {};
    for (const p of d?.policies ?? []) {
      if (!p.writable) continue;
      const f = policyForm[p.id];
      if (!f) continue;
      policies[p.id] = {
        governor: f.governor || null,
        min_khz: f.min_khz ? Number(f.min_khz) : null,
        max_khz: f.max_khz ? Number(f.max_khz) : null,
      };
    }
    const cores = {};
    for (const c of d?.cores ?? []) {
      if (c.id > 0 && c.writable && coreForm[c.id] != null) {
        cores[c.id] = Boolean(coreForm[c.id]);
      }
    }
    await op.run(
      async () => {
        const next = await api.request("/cpu-tune", {
          method: "POST",
          body: { persist, policies, cores },
        });
        resource.setData(next);
        syncFromData(next);
      },
      { write: true, message: "CPU 调频与核心设置已应用" },
    );
  }

  async function resetBaseline() {
    if (
      !(await ask({
        title: "恢复启动基线？",
        body: (
          <Text size="sm">
            将恢复设备启动时的原始调速器、频率范围和核心状态，并取消开机自动应用。
          </Text>
        ),
        confirm: "恢复基线",
      }))
    ) {
      return;
    }
    await op.run(
      async () => {
        const next = await api.request("/cpu-tune/reset", {
          method: "POST",
          body: {},
        });
        resource.setData(next);
        syncFromData(next);
      },
      { write: true, message: "已恢复启动基线" },
    );
  }

  const policies = d?.policies ?? [];
  const cores = d?.cores ?? [];
  const zones = d?.zones ?? [];
  const anyWritable =
    policies.some((p) => p.writable) || cores.some((c) => c.writable);

  return (
    <Stack>
      <LoadState resource={resource}>
        <Panel
          title="CPU 频率与调速策略"
          icon={Cpu}
          right={
            <Group gap="xs">
              {dirty && (
                <Badge color="yellow" variant="light">
                  有未应用修改
                </Badge>
              )}
              <RefreshButton
                resource={{
                  ...resource,
                  refresh: async () => {
                    setDirty(false);
                    await resource.refresh();
                  },
                }}
                disabled={op.busy}
              />
            </Group>
          }
        >
          <Stack gap="md">
            {policies.length === 0 ? (
              <Alert color="gray" variant="light">
                当前内核未暴露 cpufreq 调频接口。
              </Alert>
            ) : (
              <SimpleGrid cols={{ base: 1, lg: 2 }}>
                {policies.map((p) => {
                  const f = policyForm[p.id] ?? {
                    governor: p.governor,
                    min_khz: p.min_khz,
                    max_khz: p.max_khz,
                  };
                  const freqOpts = (p.frequencies ?? []).map((k) => ({
                    value: String(k),
                    label: `${(k / 1000).toFixed(0)} MHz`,
                  }));
                  return (
                    <Panel
                      key={p.id}
                      title={`CPU ${p.cpus} (${p.id})`}
                      right={
                        <Badge variant="light" color="blue">
                          {fmtMhz(p.current_khz)}
                        </Badge>
                      }
                    >
                      <Stack gap="xs">
                        <InfoGrid
                          items={[
                            [
                              "硬件范围",
                              `${fmtMhz(p.hw_min_khz)} – ${fmtMhz(p.hw_max_khz)}`,
                            ],
                            ["驱动", p.driver || "—"],
                          ]}
                        />
                        <Select
                          label="调速器"
                          size="xs"
                          disabled={!p.writable || op.busy}
                          value={f.governor || null}
                          data={(p.governors ?? []).map((g) => ({
                            value: g,
                            label: g,
                          }))}
                          onChange={(v) => {
                            setDirty(true);
                            setPolicyForm((prev) => ({
                              ...prev,
                              [p.id]: { ...f, governor: v || "" },
                            }));
                          }}
                        />
                        <SimpleGrid cols={2}>
                          {freqOpts.length > 0 ? (
                            <Select
                              label="最低频率"
                              size="xs"
                              disabled={!p.writable || op.busy}
                              value={f.min_khz ? String(f.min_khz) : null}
                              data={freqOpts}
                              onChange={(v) => {
                                setDirty(true);
                                setPolicyForm((prev) => ({
                                  ...prev,
                                  [p.id]: { ...f, min_khz: Number(v) || 0 },
                                }));
                              }}
                            />
                          ) : (
                            <NumberInput
                              label="最低频率 (kHz)"
                              size="xs"
                              disabled={!p.writable || op.busy}
                              value={f.min_khz || 0}
                              onChange={(v) => {
                                setDirty(true);
                                setPolicyForm((prev) => ({
                                  ...prev,
                                  [p.id]: { ...f, min_khz: Number(v) || 0 },
                                }));
                              }}
                            />
                          )}
                          {freqOpts.length > 0 ? (
                            <Select
                              label="最高频率"
                              size="xs"
                              disabled={!p.writable || op.busy}
                              value={f.max_khz ? String(f.max_khz) : null}
                              data={freqOpts}
                              onChange={(v) => {
                                setDirty(true);
                                setPolicyForm((prev) => ({
                                  ...prev,
                                  [p.id]: { ...f, max_khz: Number(v) || 0 },
                                }));
                              }}
                            />
                          ) : (
                            <NumberInput
                              label="最高频率 (kHz)"
                              size="xs"
                              disabled={!p.writable || op.busy}
                              value={f.max_khz || 0}
                              onChange={(v) => {
                                setDirty(true);
                                setPolicyForm((prev) => ({
                                  ...prev,
                                  [p.id]: { ...f, max_khz: Number(v) || 0 },
                                }));
                              }}
                            />
                          )}
                        </SimpleGrid>
                      </Stack>
                    </Panel>
                  );
                })}
              </SimpleGrid>
            )}

            {cores.length > 1 && (
              <Group gap="md" wrap="wrap">
                {cores.map((c) => (
                  <Switch
                    key={c.id}
                    label={`CPU ${c.id}${c.id === 0 ? "（主核）" : ""}`}
                    checked={Boolean(coreForm[c.id] ?? c.online)}
                    disabled={!c.writable || op.busy}
                    onChange={(e) => {
                      setDirty(true);
                      setCoreForm((prev) => ({
                        ...prev,
                        [c.id]: e.currentTarget.checked,
                      }));
                    }}
                  />
                ))}
              </Group>
            )}

            {anyWritable && (
              <Stack gap="xs">
                <Switch
                  label="开机自动应用 CPU 设置"
                  description="未勾选时仅对本次运行生效，并清除已保存的开机配置。"
                  checked={persist}
                  disabled={op.busy}
                  onChange={(e) => {
                    setDirty(true);
                    setPersist(e.currentTarget.checked);
                  }}
                />
                <Group>
                  <Button loading={op.busy} onClick={() => void applySettings()}>
                    应用设置
                  </Button>
                  <Button
                    variant="default"
                    leftSection={<RotateCcw size={14} />}
                    loading={op.busy}
                    onClick={() => void resetBaseline()}
                  >
                    恢复启动基线
                  </Button>
                </Group>
              </Stack>
            )}
          </Stack>
        </Panel>

        <Panel title={`温度传感器（${zones.length} 路）`} icon={Thermometer}>
          {zones.length === 0 ? (
            <Text size="sm" c="dimmed">
              未检测到可读温度传感器。
            </Text>
          ) : (
            <Table.ScrollContainer minWidth={420}>
              <Table striped highlightOnHover verticalSpacing="xs">
                <Table.Thead>
                  <Table.Tr>
                    <Table.Th>传感器</Table.Th>
                    <Table.Th>当前温度</Table.Th>
                    <Table.Th>温控策略 / 阈值</Table.Th>
                  </Table.Tr>
                </Table.Thead>
                <Table.Tbody>
                  {zones.map((z) => {
                    const deg = (z.temp_mc / 1000).toFixed(1);
                    const hot = z.temp_mc >= 75000;
                    const warm = z.temp_mc >= 55000;
                    const trips = (z.trips ?? [])
                      .slice(0, 3)
                      .map(
                        (t) =>
                          `${t.kind || `#${t.id}`} ${(t.temp_mc / 1000).toFixed(0)}℃`,
                      )
                      .join(" · ");
                    return (
                      <Table.Tr key={z.id}>
                        <Table.Td>
                          <Text size="xs" fw={500}>
                            {z.name}
                          </Text>
                        </Table.Td>
                        <Table.Td>
                          <Badge
                            size="sm"
                            variant="light"
                            color={hot ? "red" : warm ? "yellow" : "teal"}
                          >
                            {deg} ℃
                          </Badge>
                        </Table.Td>
                        <Table.Td>
                          <Text size="xs" c="dimmed">
                            {[z.policy, trips].filter(Boolean).join(" · ") || "—"}
                          </Text>
                        </Table.Td>
                      </Table.Tr>
                    );
                  })}
                </Table.Tbody>
              </Table>
            </Table.ScrollContainer>
          )}
        </Panel>
      </LoadState>
    </Stack>
  );
}
