import React, { useEffect, useState } from "react";
import {
  ActionIcon,
  Alert,
  Badge,
  Button,
  Group,
  Modal,
  Stack,
  Table,
  Text,
  TextInput,
  Tooltip,
} from "@mantine/core";
import { Edit3, Pin, Plus, Trash2 } from "lucide-react";
import { Panel } from "./ui.jsx";

const ERROR_MESSAGES = {
  invalid_mac: "MAC 地址格式无效（需为单播 MAC，如 aa:bb:cc:dd:ee:ff）",
  invalid_static_ip: "IPv4 地址格式无效",
  static_ip_out_of_subnet: "IP 必须位于当前 LAN 网段内，且不能是网关、网络号或广播地址",
  duplicate_static_ip: "该 IP 已被另一台设备占用",
  too_many_static_leases: "已达静态分配数量上限（最多 64 条）",
  static_leases_unsupported: "当前设备不支持 dnsmasq 静态地址分配",
  lan_unavailable: "尚未读取到当前 LAN 网段信息",
  static_lease_save_failed: "保存静态分配文件失败",
  dnsmasq_apply_failed: "dnsmasq 校验或重载失败，已自动回滚",
};

export function staticLeaseErrorText(err) {
  const raw = typeof err === "string" ? err : err?.message || "";
  return ERROR_MESSAGES[raw] || raw || "操作失败";
}

export function StaticLeaseModal({
  opened,
  onClose,
  initial,
  lanHint,
  busy,
  onSave,
  onRemove,
}) {
  const [mac, setMac] = useState("");
  const [ip, setIp] = useState("");
  const [name, setName] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    if (!opened) return;
    setMac(initial?.mac ?? "");
    setIp(initial?.ip ?? "");
    setName(initial?.name ?? "");
    setError("");
  }, [opened, initial]);

  const lockMac = Boolean(initial?.lockMac);
  const existing = Boolean(initial?.existing);

  async function submit(e) {
    e?.preventDefault?.();
    const m = mac.trim();
    const addr = ip.trim();
    if (!m) {
      setError("请输入 MAC 地址");
      return;
    }
    if (!addr) {
      setError("请输入要绑定的固定 IPv4 地址");
      return;
    }
    setError("");
    try {
      await onSave({ mac: m, ip: addr, name: name.trim() });
      onClose();
    } catch (err) {
      setError(staticLeaseErrorText(err));
    }
  }

  return (
    <Modal
      opened={opened}
      onClose={busy ? () => {} : onClose}
      title={
        <Group gap="xs">
          <Pin size={16} />
          <Text fw={650}>{existing ? "管理固定 IP 绑定" : "固定内网 IP（IP-MAC 绑定）"}</Text>
        </Group>
      }
      centered
      radius="lg"
    >
      <form onSubmit={submit}>
        <Stack gap="sm">
          <TextInput
            label="设备 MAC 地址"
            placeholder="例如 3e:dd:93:89:92:27"
            value={mac}
            readOnly={lockMac}
            disabled={busy}
            styles={{ input: { fontFamily: "var(--mono)" } }}
            onChange={(e) => setMac(e.target.value)}
          />
          <TextInput
            label="固定内网 IP"
            description={lanHint ? `当前局域网范围：${lanHint}` : "填写当前 LAN 网段内的 IPv4 地址"}
            placeholder="例如 192.168.0.100"
            value={ip}
            disabled={busy}
            styles={{ input: { fontFamily: "var(--mono)" } }}
            onChange={(e) => setIp(e.target.value)}
            data-autofocus
          />
          <TextInput
            label="备注名称（可选）"
            placeholder="例如 客厅电脑 / 手机"
            value={name}
            disabled={busy}
            onChange={(e) => setName(e.target.value)}
          />
          {error && (
            <Alert color="red" variant="light" radius="md" py="xs">
              <Text size="xs">{error}</Text>
            </Alert>
          )}
          <Alert color="blue" variant="light" radius="md" py="xs">
            <Text size="xs" lh={1.6}>
              保存后会立即热重载 dnsmasq，设备重连 Wi-Fi 或重新插拔 USB 即可获取该固定
              IP。手机端建议在该热点详情中关闭“随机/私有 MAC”。
            </Text>
          </Alert>
          <Group justify="space-between" mt="xs">
            {existing && onRemove ? (
              <Button
                variant="light"
                color="red"
                leftSection={<Trash2 size={14} />}
                loading={busy}
                onClick={async () => {
                  setError("");
                  try {
                    await onRemove(mac.trim());
                    onClose();
                  } catch (err) {
                    setError(staticLeaseErrorText(err));
                  }
                }}
              >
                解除绑定
              </Button>
            ) : (
              <span />
            )}
            <Group gap="xs">
              <Button variant="default" disabled={busy} onClick={onClose}>
                取消
              </Button>
              <Button type="submit" loading={busy}>
                保存绑定
              </Button>
            </Group>
          </Group>
        </Stack>
      </form>
    </Modal>
  );
}

export function StaticLeasesPanel({
  data,
  busy,
  onSave,
  onRemove,
}) {
  const [modalState, setModalState] = useState(null);
  const leases = Array.isArray(data?.leases) ? data.leases : [];
  const supported = Boolean(data?.supported);
  const lanHint =
    data?.dhcp_start && data?.dhcp_end
      ? `${data.dhcp_start} – ${data.dhcp_end}（网关 ${data.ip ?? "—"}）`
      : data?.ip
        ? `网关 ${data.ip} / ${data.netmask ?? "255.255.255.0"}`
        : "";

  return (
    <>
      <Panel
        title={`DHCP 静态地址分配 (${leases.length})`}
        icon={Pin}
        right={
          supported ? (
            <Button
              size="compact-xs"
              variant="light"
              leftSection={<Plus size={13} />}
              disabled={busy}
              onClick={() =>
                setModalState({
                  mac: "",
                  ip: data?.ip ? data.ip.replace(/\.\d+$/, ".") : "192.168.0.",
                  name: "",
                  lockMac: false,
                  existing: false,
                })
              }
            >
              新增绑定
            </Button>
          ) : null
        }
      >
        <Stack gap="sm">
          <Text size="xs" c="dimmed">
            按设备 MAC 分配固定内网 IP（IP-MAC 绑定）。规则通过原厂 dnsmasq
            生效，即使停止或卸载 datad 也不会影响正常上网；也可在「已连设备」页一键固定在线设备的 IP。
          </Text>
          {!supported ? (
            <Text size="xs" c="dimmed">
              当前固件环境未检测到 dnsmasq conf-dir，暂不支持静态地址分配。
            </Text>
          ) : leases.length === 0 ? (
            <Text size="xs" c="dimmed">
              尚未添加任何固定 IP 绑定。
            </Text>
          ) : (
            <Table.ScrollContainer minWidth={480}>
              <Table striped highlightOnHover verticalSpacing="xs">
                <Table.Thead>
                  <Table.Tr>
                    <Table.Th>固定 IP</Table.Th>
                    <Table.Th>MAC 地址</Table.Th>
                    <Table.Th>备注</Table.Th>
                    <Table.Th>状态</Table.Th>
                    <Table.Th ta="right">操作</Table.Th>
                  </Table.Tr>
                </Table.Thead>
                <Table.Tbody>
                  {leases.map((entry) => (
                    <Table.Tr key={entry.mac}>
                      <Table.Td ff="monospace" fw={600}>
                        {entry.ip}
                      </Table.Td>
                      <Table.Td ff="monospace" fz="xs">
                        {entry.mac}
                      </Table.Td>
                      <Table.Td fz="xs">{entry.name || "—"}</Table.Td>
                      <Table.Td>
                        <Badge
                          size="xs"
                          variant="light"
                          color={entry.active ? "teal" : "orange"}
                        >
                          {entry.active ? "生效中" : "网段不匹配"}
                        </Badge>
                      </Table.Td>
                      <Table.Td>
                        <Group gap={4} justify="flex-end" wrap="nowrap">
                          <Tooltip label="编辑">
                            <ActionIcon
                              size="sm"
                              variant="subtle"
                              disabled={busy}
                              onClick={() =>
                                setModalState({
                                  mac: entry.mac,
                                  ip: entry.ip,
                                  name: entry.name,
                                  lockMac: true,
                                  existing: true,
                                })
                              }
                            >
                              <Edit3 size={14} />
                            </ActionIcon>
                          </Tooltip>
                          <Tooltip label="解除绑定">
                            <ActionIcon
                              size="sm"
                              variant="subtle"
                              color="red"
                              disabled={busy}
                              onClick={() => void onRemove(entry.mac)}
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
      <StaticLeaseModal
        opened={Boolean(modalState)}
        onClose={() => setModalState(null)}
        initial={modalState}
        lanHint={lanHint}
        busy={busy}
        onSave={onSave}
        onRemove={onRemove}
      />
    </>
  );
}
