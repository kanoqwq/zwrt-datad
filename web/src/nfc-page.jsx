import React, { useEffect, useState } from "react";
import {
  Alert,
  Badge,
  Button,
  Group,
  SegmentedControl,
  Stack,
  Switch,
  Text,
} from "@mantine/core";
import { Nfc } from "lucide-react";
import { useOperation, usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { InfoGrid, Panel } from "./ui.jsx";

async function loadNfc(api) {
  const [opts, state, wifi] = await Promise.all([
    api.control("device.options.status"),
    api.request("/state").catch(() => null),
    api.control("wifi.status").catch(() => null),
  ]);
  return { opts, state, wifi };
}

export function NfcPage() {
  const api = usePageApi();
  const op = useOperation();
  const resource = useResource(() => loadNfc(api), []);
  const opts = resource.data?.opts;
  const wlan = resource.data?.state?.wlan;
  const wifi = resource.data?.wifi;

  const [enabled, setEnabled] = useState(false);
  const [flag, setFlag] = useState("1");

  const merged = wlan?.band_steering_enabled === 1;
  const options = merged
    ? [
        { value: "1", label: "主网络（双频合一）", section: "main_2g" },
        { value: "3", label: "访客网络", section: "guest_2g" },
      ]
    : [
        { value: "1", label: "2.4 GHz 主网络", section: "main_2g" },
        { value: "2", label: "5 GHz 主网络", section: "main_5g" },
        { value: "3", label: "访客网络", section: "guest_2g" },
      ];

  useEffect(() => {
    if (!opts) return;
    setEnabled(opts.nfc_enabled === 1);
    const f = String(opts.nfc_flag ?? 1);
    setFlag(merged && f === "2" ? "1" : f);
  }, [opts, merged]);

  const currentOpt = options.find((o) => o.value === flag) || options[0];
  const sec = wifi?.[currentOpt.section];
  const moduleOn = wlan?.enabled === 1;
  const targetEnabled =
    sec != null ? moduleOn && String(sec.disabled) === "0" : null;
  const dirty =
    opts != null &&
    (enabled !== (opts.nfc_enabled === 1) ||
      Number(flag) !== Number(opts.nfc_flag ?? 1));

  async function save() {
    await op.run(
      async () => {
        await api.control("nfc.set", {
          enabled: enabled ? 1 : 0,
          flag: Number(flag),
        });
        const next = await loadNfc(api);
        resource.setData(next);
      },
      { write: true, message: "NFC 设置已保存" },
    );
  }

  return (
    <Stack>
      <LoadState resource={resource}>
        <Panel
          title="NFC 一碰连设置"
          icon={Nfc}
          right={
            <Group gap="xs">
              <Badge color={enabled ? "teal" : "gray"} variant="light">
                {enabled ? "已开启" : "已关闭"}
              </Badge>
              <RefreshButton resource={resource} disabled={op.busy} />
            </Group>
          }
        >
          <Stack gap="md">
            {opts && !opts.nfc_valid && (
              <Alert color="yellow" variant="light">
                设备暂未返回有效的 NFC 状态，请刷新后重试。
              </Alert>
            )}
            <Switch
              label="NFC 一碰连"
              description="支持 NFC 的手机轻触机身感应区即可自动连接所选 Wi-Fi 热点。"
              checked={enabled}
              disabled={op.busy || !opts?.nfc_valid}
              onChange={(e) => setEnabled(e.currentTarget.checked)}
            />
            <div>
              <Text size="xs" fw={500} mb={6}>
                轻触后连接的 Wi-Fi 网络
              </Text>
              <SegmentedControl
                value={flag}
                disabled={op.busy || !opts?.nfc_valid}
                onChange={setFlag}
                data={options.map((o) => ({ value: o.value, label: o.label }))}
              />
            </div>
            <InfoGrid
              items={[
                ["目标网络名称", sec?.ssid || "未读取"],
                [
                  "目标网络状态",
                  targetEnabled === true
                    ? "已开启"
                    : targetEnabled === false
                      ? "未开启"
                      : "待确认",
                ],
              ]}
            />
            {enabled && targetEnabled === false && (
              <Alert color="red" variant="light">
                所选 Wi-Fi 网络当前未开启，请先在「热点设置」中启用该网络后再开启 NFC。
              </Alert>
            )}
            <Group>
              <Button
                loading={op.busy}
                disabled={
                  !opts?.nfc_valid ||
                  !dirty ||
                  (enabled && targetEnabled === false)
                }
                onClick={() => void save()}
              >
                保存 NFC 设置
              </Button>
            </Group>
          </Stack>
        </Panel>
      </LoadState>
    </Stack>
  );
}
