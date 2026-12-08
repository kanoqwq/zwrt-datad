import React, { useEffect, useState } from "react";
import {
  ActionIcon,
  Alert,
  Badge,
  Button,
  Code,
  Group,
  SimpleGrid,
  Stack,
  Switch,
  Table,
  Text,
  Textarea,
  TextInput,
  Tooltip,
} from "@mantine/core";
import {
  CheckCircle2,
  Plus,
  RefreshCw,
  Search,
  Shield,
  ShieldBan,
  Trash2,
  AlertTriangle,
} from "lucide-react";
import { useDirtyGuard, useOperation, usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { InfoGrid, Panel, notify } from "./ui.jsx";

const PRESET_SUBSCRIPTIONS = [
  {
    id: "antiad",
    name: "anti-AD（中文精简去广告）",
    url: "https://anti-ad.net/adguard.txt",
  },
  {
    id: "adguard_dns",
    name: "AdGuard DNS Filter",
    url: "https://adguardteam.github.io/AdGuardSDNSFilter/Filters/filter.txt",
  },
];

function formatTime(ts) {
  if (!ts) return "未更新";
  try {
    return new Date(ts * 1000).toLocaleString("zh-CN", {
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return String(ts);
  }
}

export function AdblockPage() {
  const api = usePageApi();
  const res = useResource(() => api.request("/adblock"), []);
  const saveOp = useOperation();
  const refreshOp = useOperation();
  const testOp = useOperation();

  const [enabled, setEnabled] = useState(false);
  const [blockDot, setBlockDot] = useState(false);
  const [blockDoh, setBlockDoh] = useState(false);
  const [interceptDns, setInterceptDns] = useState(false);
  const [customRules, setCustomRules] = useState("");
  const [subs, setSubs] = useState([]);
  const [dirty, setDirty] = useState(false);

  const [newName, setNewName] = useState("");
  const [newUrl, setNewUrl] = useState("");
  const [testDomain, setTestDomain] = useState("");
  const [testResult, setTestResult] = useState(null);

  useDirtyGuard(dirty);

  const data = res.data;

  useEffect(() => {
    if (!data) return;
    setEnabled(!!data.enabled);
    setBlockDot(!!data.block_dot);
    setBlockDoh(!!data.block_doh);
    setInterceptDns(!!data.intercept_dns);
    setCustomRules(typeof data.custom_rules === "string" ? data.custom_rules : "");
    setSubs(Array.isArray(data.subscriptions) ? data.subscriptions : []);
    setDirty(false);
  }, [data]);

  function buildPayload(overrides = {}) {
    return {
      enabled,
      block_dot: blockDot,
      block_doh: blockDoh,
      intercept_dns: interceptDns,
      custom_rules: customRules,
      subscriptions: subs,
      ...overrides,
    };
  }

  async function saveConfig(overrides = {}, successMsg = "已保存并应用 DNS 过滤规则") {
    await saveOp.run(
      async () => {
        const payload = buildPayload(overrides);
        const reply = await api.request("/adblock/config", {
          method: "POST",
          body: payload,
          timeout: 30000,
        });
        if (reply?.error) {
          throw new Error(reply.message || reply.error);
        }
        res.setData(reply);
        setDirty(false);
      },
      { write: true, message: successMsg },
    );
  }

  async function refreshSubs(id = null) {
    if (dirty) {
      notify("请先点击「保存并应用」保存订阅改动，再更新规则", true);
      return;
    }
    await refreshOp.run(async () => {
      const reply = await api.request("/adblock/subscriptions/refresh", {
        method: "POST",
        body: id ? { id } : {},
        timeout: 60000,
      });
      if (reply?.error) {
        throw new Error(reply.message || reply.error);
      }
      res.setData(reply);
      if (reply.failed > 0) {
        notify(`更新完成：成功 ${reply.refreshed ?? 0} 个，失败 ${reply.failed} 个`, true);
      } else {
        notify(`已更新 ${reply.refreshed ?? 0} 个订阅源并重载 dnsmasq`, false);
      }
    });
  }

  async function runDomainTest(e) {
    e?.preventDefault?.();
    const d = testDomain.trim();
    if (!d) return;
    await testOp.run(async () => {
      const reply = await api.request("/adblock/test", {
        method: "POST",
        body: { domain: d },
      });
      setTestResult(reply);
    });
  }

  function addSubscription() {
    const url = newUrl.trim();
    if (!url) {
      notify("请填写订阅链接（http:// 或 https://）", true);
      return;
    }
    if (subs.length >= 8) {
      notify("最多支持添加 8 个订阅源", true);
      return;
    }
    const id = `sub_${Date.now().toString(36).slice(-6)}`;
    const name = newName.trim() || `订阅 ${subs.length + 1}`;
    setSubs((prev) => [
      ...prev,
      { id, name, url, enabled: true, rule_count: 0, updated_at: 0, last_error: "" },
    ]);
    setNewName("");
    setNewUrl("");
    setDirty(true);
  }

  function applyPreset(preset) {
    if (subs.some((s) => s.url === preset.url)) {
      notify(`订阅「${preset.name}」已在列表中`, true);
      return;
    }
    if (subs.length >= 8) {
      notify("最多支持添加 8 个订阅源", true);
      return;
    }
    setSubs((prev) => [
      ...prev,
      {
        id: preset.id,
        name: preset.name,
        url: preset.url,
        enabled: true,
        rule_count: 0,
        updated_at: 0,
        last_error: "",
      },
    ]);
    setDirty(true);
  }

  const stats = data?.stats || {};
  const warnings = Array.isArray(data?.warnings) ? data.warnings : [];

  return (
    <LoadState resource={res}>
      {data && (
        <Stack gap="md">
          <Panel
            title="DNS 广告过滤"
            description="基于本机 dnsmasq 实现类 AdGuard Home 域名拦截与防绕过，不影响高通 IPA 硬件转发。"
            right={
              <Group gap="xs">
                <RefreshButton resource={res} />
                <Button
                  size="xs"
                  loading={saveOp.busy}
                  disabled={!dirty}
                  onClick={() => saveConfig()}
                >
                  保存并应用
                </Button>
              </Group>
            }
          >
            <Stack gap="md">
              {!data.supported && (
                <Alert
                  color="yellow"
                  variant="light"
                  icon={<AlertTriangle size={16} />}
                  title="当前环境未检测到 dnsmasq conf-dir"
                >
                  规则仍可编辑和保存，但仅在带 <Code>/tmp/dnsmasq.conf</Code> 与{" "}
                  <Code>conf-dir=/tmp/dnsmasq.d</Code> 的设备上生效。
                </Alert>
              )}
              {data.last_error && (
                <Alert color="red" variant="light" title="最近一次应用失败">
                  {data.last_error}
                </Alert>
              )}
              <Group justify="space-between" wrap="wrap" gap="sm">
                <Group gap="sm">
                  <Switch
                    size="md"
                    checked={enabled}
                    label={enabled ? "DNS 过滤已开启" : "DNS 过滤已关闭"}
                    onChange={(e) => {
                      const next = e.currentTarget.checked;
                      setEnabled(next);
                      void saveConfig(
                        { enabled: next },
                        next ? "已开启 DNS 广告过滤" : "已关闭 DNS 广告过滤",
                      );
                    }}
                    disabled={saveOp.busy}
                  />
                  <Badge
                    variant="light"
                    color={enabled ? (data.dnsmasq_active ? "teal" : "blue") : "gray"}
                  >
                    {enabled ? (data.dnsmasq_active ? "运行中" : "已启用") : "未启用"}
                  </Badge>
                  {dirty && (
                    <Badge variant="light" color="orange">
                      有未保存修改
                    </Badge>
                  )}
                </Group>
              </Group>

              <InfoGrid
                items={[
                  ["生效拦截域名", `${stats.total_rules ?? 0} 条`],
                  [
                    "泛域名 / 精确 hosts",
                    `${stats.wildcard_rules ?? 0} / ${stats.hosts_rules ?? 0}`,
                  ],
                  [
                    "白名单 / 自定义解析",
                    `${stats.allow_rules ?? 0} / ${stats.custom_maps ?? 0}`,
                  ],
                  [
                    "防绕过防火墙",
                    data.firewall_active ? "已生效（IPA 硬件转发保留）" : "未开启",
                  ],
                ]}
              />

              <form onSubmit={runDomainTest}>
                <Group align="flex-end" gap="xs" wrap="nowrap">
                  <TextInput
                    style={{ flex: 1 }}
                    label="域名规则测试"
                    placeholder="输入域名检查命中情况，如 ads.example.com"
                    value={testDomain}
                    onChange={(e) => setTestDomain(e.currentTarget.value)}
                  />
                  <Button
                    type="submit"
                    variant="light"
                    leftSection={<Search size={14} />}
                    loading={testOp.busy}
                  >
                    测试
                  </Button>
                </Group>
              </form>
              {testResult && (
                <Alert
                  variant="light"
                  color={
                    testResult.action === "blocked"
                      ? "red"
                      : testResult.action === "allowed"
                        ? "teal"
                        : testResult.action === "mapped"
                          ? "blue"
                          : "gray"
                  }
                  icon={
                    testResult.action === "blocked" ? (
                      <ShieldBan size={16} />
                    ) : (
                      <CheckCircle2 size={16} />
                    )
                  }
                >
                  <Group gap="xs" wrap="wrap">
                    <Text size="sm" fw={600}>
                      {testResult.domain}
                    </Text>
                    <Text size="sm">
                      {testResult.action === "blocked"
                        ? `会被拦截（命中 ${testResult.matched}）`
                        : testResult.action === "allowed"
                          ? `白名单放行（命中 ${testResult.matched}）`
                          : testResult.action === "mapped"
                            ? `自定义解析 → ${(testResult.ips || []).join(", ")}`
                            : testResult.action === "invalid"
                              ? "不是有效的域名格式"
                              : "未命中拦截规则（正常放行）"}
                    </Text>
                    {!testResult.enabled && (
                      <Badge size="xs" color="gray" variant="light">
                        当前总开关未开
                      </Badge>
                    )}
                  </Group>
                </Alert>
              )}
            </Stack>
          </Panel>

          <Panel
            title="防下游绕过（Do* 全协议，不伤 IPA 硬件转发）"
            description="仅匹配 53、853/784/8853/5443 专用加密 DNS 端口及公共 DNS 解析器 IP/网段的 443（TCP/UDP），普通 HTTPS 与 QUIC 流量全程保留硬件转发。"
          >
            <SimpleGrid cols={{ base: 1, sm: 3 }} spacing="md">
              <Switch
                checked={interceptDns}
                label="接管 IPv4 / IPv6 明文 DNS（53）"
                description="强制 IPv4/IPv6 下游 53 端口查询走本机 dnsmasq，同时重写 radvd/dhcp6s 为本机 IPv6"
                onChange={(e) => {
                  setInterceptDns(e.currentTarget.checked);
                  setDirty(true);
                }}
              />
              <Switch
                checked={blockDot}
                label="拦截 DoT / DoQ / DNSCrypt"
                description="IPv4/IPv6 的 853（DoT/DoQ）、784/8853（DoQ）、5443（DNSCrypt）立即 REJECT，客户端无感回落"
                onChange={(e) => {
                  setBlockDot(e.currentTarget.checked);
                  setDirty(true);
                }}
              />
              <Switch
                checked={blockDoh}
                label="拦截 DoH / DoH3 / ODoH / DDR"
                description="屏蔽 DDR（_dns.resolver.arpa）、Canary、常见 DoH/ODoH 域名，并用 ipset 拦截其 IP:443 TCP+UDP"
                onChange={(e) => {
                  setBlockDoh(e.currentTarget.checked);
                  setDirty(true);
                }}
              />
            </SimpleGrid>
          </Panel>

          <Panel
            title="自定义过滤规则（兼容 AdGuard Home 语法）"
            description="支持 ||domain^ 泛域名拦截、@@||sub.domain^ 白名单放行、0.0.0.0 domain 或纯域名精确拦截、192.168.0.10 nas.local 自定义解析，! 或 # 开头为注释。"
            right={
              <Button
                size="xs"
                loading={saveOp.busy}
                disabled={!dirty}
                onClick={() => saveConfig()}
              >
                保存并应用
              </Button>
            }
          >
            <Stack gap="sm">
              <Textarea
                minRows={9}
                maxRows={18}
                autosize
                styles={{
                  input: {
                    fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
                    fontSize: "12.5px",
                  },
                }}
                placeholder={[
                  "! 示例：屏蔽某广告域及全部子域名",
                  "||doubleclick.net^",
                  "! 示例：放行父域名下的单个子域名",
                  "@@||safe.doubleclick.net^",
                  "! 示例：自定义内网域名解析",
                  "192.168.0.10 nas.local",
                ].join("\n")}
                value={customRules}
                onChange={(e) => {
                  setCustomRules(e.currentTarget.value);
                  setDirty(true);
                }}
              />
              {warnings.length > 0 && (
                <Alert color="yellow" variant="light" title="规则解析提示">
                  <Stack gap={2}>
                    {warnings.map((w, i) => (
                      <Text key={i} size="xs">
                        {w}
                      </Text>
                    ))}
                  </Stack>
                </Alert>
              )}
            </Stack>
          </Panel>

          <Panel
            title="远程规则订阅（手动更新）"
            description="支持 AdGuard Home 域名规则或标准 hosts 订阅链接（最多 8 个，总规则上限 12 万条，单文件上限 8 MiB）。"
            right={
              <Group gap="xs">
                <Button
                  size="xs"
                  variant="light"
                  leftSection={<RefreshCw size={14} />}
                  loading={refreshOp.busy}
                  disabled={subs.length === 0}
                  onClick={() => refreshSubs(null)}
                >
                  更新全部已启用
                </Button>
                <Button
                  size="xs"
                  loading={saveOp.busy}
                  disabled={!dirty}
                  onClick={() => saveConfig()}
                >
                  保存订阅列表
                </Button>
              </Group>
            }
          >
            <Stack gap="sm">
              <Group gap="xs" wrap="wrap">
                <Text size="xs" c="dimmed">
                  快速填入常用源：
                </Text>
                {PRESET_SUBSCRIPTIONS.map((p) => (
                  <Button
                    key={p.id}
                    size="compact-xs"
                    variant="default"
                    leftSection={<Shield size={12} />}
                    onClick={() => applyPreset(p)}
                  >
                    {p.name}
                  </Button>
                ))}
              </Group>

              <Group align="flex-end" gap="xs" wrap="wrap">
                <TextInput
                  label="名称"
                  placeholder="如 anti-AD"
                  style={{ width: 160 }}
                  value={newName}
                  onChange={(e) => setNewName(e.currentTarget.value)}
                />
                <TextInput
                  label="订阅链接"
                  placeholder="https://example.com/adguard.txt"
                  style={{ flex: 1, minWidth: 220 }}
                  value={newUrl}
                  onChange={(e) => setNewUrl(e.currentTarget.value)}
                />
                <Button
                  variant="light"
                  leftSection={<Plus size={14} />}
                  onClick={addSubscription}
                >
                  添加
                </Button>
              </Group>

              {subs.length === 0 ? (
                <Text size="sm" c="dimmed">
                  暂未添加订阅源。可以只使用上方自定义规则，或添加一个远程规则订阅后点击保存并更新。
                </Text>
              ) : (
                <Table.ScrollContainer minWidth={560}>
                  <Table striped highlightOnHover verticalSpacing="xs">
                    <Table.Thead>
                      <Table.Tr>
                        <Table.Th>启用</Table.Th>
                        <Table.Th>名称 / 链接</Table.Th>
                        <Table.Th>规则数</Table.Th>
                        <Table.Th>上次更新</Table.Th>
                        <Table.Th ta="right">操作</Table.Th>
                      </Table.Tr>
                    </Table.Thead>
                    <Table.Tbody>
                      {subs.map((s) => (
                        <Table.Tr key={s.id}>
                          <Table.Td>
                            <Switch
                              size="xs"
                              checked={!!s.enabled}
                              onChange={(e) => {
                                const checked = e.currentTarget.checked;
                                setSubs((prev) =>
                                  prev.map((item) =>
                                    item.id === s.id
                                      ? { ...item, enabled: checked }
                                      : item,
                                  ),
                                );
                                setDirty(true);
                              }}
                            />
                          </Table.Td>
                          <Table.Td>
                            <Text size="sm" fw={500}>
                              {s.name}
                            </Text>
                            <Text size="xs" c="dimmed" lineClamp={1}>
                              {s.url}
                            </Text>
                            {s.last_error && (
                              <Text size="xs" c="red">
                                失败：{s.last_error}
                              </Text>
                            )}
                          </Table.Td>
                          <Table.Td>
                            <Badge variant="light" size="sm">
                              {s.rule_count ?? 0}
                            </Badge>
                          </Table.Td>
                          <Table.Td>
                            <Text size="xs" c="dimmed">
                              {formatTime(s.updated_at)}
                            </Text>
                          </Table.Td>
                          <Table.Td>
                            <Group justify="flex-end" gap={4} wrap="nowrap">
                              <Tooltip label="立即拉取更新">
                                <ActionIcon
                                  variant="subtle"
                                  size="sm"
                                  loading={refreshOp.busy}
                                  onClick={() => refreshSubs(s.id)}
                                >
                                  <RefreshCw size={14} />
                                </ActionIcon>
                              </Tooltip>
                              <Tooltip label="删除订阅">
                                <ActionIcon
                                  variant="subtle"
                                  color="red"
                                  size="sm"
                                  onClick={() => {
                                    setSubs((prev) =>
                                      prev.filter((item) => item.id !== s.id),
                                    );
                                    setDirty(true);
                                  }}
                                >
                                  <Trash2 size={14} />
                                </ActionIcon>
                              </Tooltip>
                            </Group>
                          </Table.Td>
                        </Table.Tr>
                      ))}
                    </Table.Tbody>
                  </Table>
                </Table.ScrollContainer>
              )}
            </Stack>
          </Panel>
        </Stack>
      )}
    </LoadState>
  );
}
