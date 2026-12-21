import React, { useEffect, useState } from "react";
import {
  Alert,
  Badge,
  Button,
  Group,
  PasswordInput,
  Progress,
  Select,
  SimpleGrid,
  Stack,
  Switch,
  Text,
  TextInput,
} from "@mantine/core";
import { Radio, Wifi } from "lucide-react";
import { integer } from "../datad-models.js";
import { changed } from "../settings-models.js";
import {
  useDirtyGuard,
  useOperation,
  usePageApi,
  useResource,
} from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { Panel, useServices } from "./ui.jsx";
const SECURITY = [
  { value: "none", label: "开放网络" },
  { value: "psk2", label: "WPA2" },
  { value: "sae", label: "WPA3" },
  { value: "sae-mixed", label: "WPA2 / WPA3" },
];
const canonical = (s) =>
  s === "psk2+ccmp" ? "psk2" : s === "psk-mixed+tkip+ccmp" ? "psk-mixed" : s;
async function loadWifi(api) {
  const [state, wifi, opts] = await Promise.all([
    api.request("/state"),
    api.control("wifi.status"),
    api.control("device.options.status").catch(() => null),
  ]);
  return { state, wifi, opts };
}
function useDfsCountdown(dfs) {
  const active = Boolean(dfs?.active);
  const rawLeft =
    typeof dfs?.remaining_seconds === "number" && dfs.remaining_seconds >= 0
      ? dfs.remaining_seconds
      : typeof dfs?.cac_seconds === "number" && dfs.cac_seconds > 0
        ? dfs.cac_seconds
        : null;
  const total =
    typeof dfs?.cac_seconds === "number" && dfs.cac_seconds > 0
      ? dfs.cac_seconds
      : rawLeft;
  const [left, setLeft] = useState(rawLeft);
  useEffect(() => {
    setLeft(active ? rawLeft : null);
  }, [active, rawLeft]);
  useEffect(() => {
    if (!active || left == null || left <= 0) return;
    const timer = setInterval(() => {
      setLeft((v) => (v != null && v > 0 ? v - 1 : 0));
    }, 1000);
    return () => clearInterval(timer);
  }, [active, left != null && left > 0]);
  return { active, left, total };
}
function DfsStatusAlert({ dfs, radioState }) {
  const { active, left, total } = useDfsCountdown(dfs);
  if (active) {
    const pct =
      total && left != null ? Math.min(100, Math.max(0, ((total - left) / total) * 100)) : 0;
    return (
      <Alert
        color="orange"
        variant="light"
        icon={<Radio size={16} />}
        title={
          <Group gap="xs" wrap="wrap">
            <span>5GHz DFS 雷达检测中</span>
            {left != null && (
              <Badge size="sm" color="orange" variant="filled">
                剩余 {left} 秒
              </Badge>
            )}
          </Group>
        }
      >
        <Stack gap={6}>
          <Text size="xs">
            正在对 5GHz
            {dfs?.channel ? ` 信道 ${dfs.channel}` : ""}
            {dfs?.freq_mhz ? ` (${dfs.freq_mhz} MHz)` : ""}
            进行法规雷达检测
            {total ? `（总计 ${total} 秒）` : ""}
            ，倒计时结束后 5GHz 热点将自动上线。
          </Text>
          {total > 0 && left != null && (
            <Progress value={pct} color="orange" size="sm" radius="xl" animated />
          )}
        </Stack>
      </Alert>
    );
  }
  if (radioState === "starting") {
    return (
      <Alert color="blue" variant="light" icon={<Radio size={16} />} py="xs">
        <Text size="xs">Wi-Fi 正在初始化无线信道，请稍候…</Text>
      </Alert>
    );
  }
  return null;
}
export function WifiPage() {
  const api = usePageApi(),
    { ask } = useServices(),
    op = useOperation(),
    resource = useResource(() => loadWifi(api)),
    [watchUntil, setWatchUntil] = useState(0);
  const state = resource.data?.state,
    wifi = resource.data?.wifi,
    opts = resource.data?.opts;
  const main2gOn = String(wifi?.main_2g?.disabled) === "0";
  const main5gOn = String(wifi?.main_5g?.disabled) === "0";
  const zeroBandsWhileModuleOn =
    state?.wlan?.enabled === 1 && wifi?.main_2g && wifi?.main_5g && !main2gOn && !main5gOn;
  const dfs = wifi?.dfs || state?.wlan?.dfs || null;
  const radioState = wifi?.radio_state || state?.wlan?.radio_state || null;
  const wlanUnknown = state?.wlan?.enabled == null;
  const watchingDfs =
    wlanUnknown ||
    Boolean(dfs?.active) ||
    radioState === "starting" ||
    watchUntil > Date.now();
  useEffect(() => {
    if (!watchingDfs) return;
    let alive = true;
    const poll = async () => {
      try {
        const next = await loadWifi(api);
        if (alive) resource.setData(next);
      } catch {
        // Wi-Fi may briefly restart during apply/DFS transition.
      }
      if (alive && watchUntil > 0 && Date.now() >= watchUntil) {
        setWatchUntil(0);
      }
    };
    const timer = setInterval(() => {
      if (!document.hidden) void poll();
    }, wlanUnknown ? 1200 : 2500);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [watchingDfs, wlanUnknown, watchUntil]);
  async function apply(action, params, verify) {
    if (
      !(await ask({
        title: "应用热点设置？",
        body: (
          <Text size="sm">
            热点可能重启，当前连接可能中断。请确认能重新连接设备。
          </Text>
        ),
      }))
    )
      return;
    await op.run(
      async () => {
        await api.control(action, params);
        const next = await loadWifi(api);
        resource.setData(next);
        if (
          action === "wifi.set_module" ||
          action === "wifi.set_dual_band" ||
          action === "wifi.configure"
        ) {
          setWatchUntil(Date.now() + 15000);
        }
        return verify(next);
      },
      {
        write: true,
        message: (yes) =>
          yes
            ? "设备配置已回读确认，热点正在应用"
            : "修改已提交，回读未确认，请重新连接设备后刷新",
      },
    );
  }
  const SLEEP_OPTIONS = [
    { value: "-1", label: "永不休眠" },
    { value: "300", label: "5 分钟" },
    { value: "600", label: "10 分钟" },
    { value: "1200", label: "20 分钟" },
    { value: "1800", label: "30 分钟" },
    { value: "3600", label: "1 小时" },
    { value: "7200", label: "2 小时" },
  ];
  return (
    <Stack>
      <LoadState resource={resource}>
        <Panel
          title="热点控制"
          icon={Wifi}
          right={<RefreshButton resource={resource} disabled={op.busy} />}
        >
          <Stack>
            <DfsStatusAlert dfs={dfs} radioState={radioState} />
            {zeroBandsWhileModuleOn && (
              <Alert color="yellow" variant="light" title="2.4 GHz 与 5 GHz 主网络均已关闭">
                <Group justify="space-between" align="center" gap="sm" wrap="wrap">
                  <Text size="xs" style={{ flex: 1 }}>
                    中兴原厂固件不支持「总开关开启但所有频段全关」，空载会异常重启 5GHz 无线并触发 DFS 检测。请关闭 Wi-Fi 总开关或重新开启任一频段。
                  </Text>
                  <Button
                    size="compact-xs"
                    variant="light"
                    color="yellow"
                    disabled={op.busy}
                    onClick={() =>
                      void apply(
                        "wifi.set_module",
                        { enabled: 0 },
                        (r) => r.state.wlan?.enabled === 0,
                      )
                    }
                  >
                    关闭 Wi-Fi 总开关
                  </Button>
                </Group>
              </Alert>
            )}
            <Switch
              label="Wi-Fi 总开关"
              description={wlanUnknown ? "正在同步无线模块状态…" : undefined}
              checked={state?.wlan?.enabled === 1}
              disabled={op.busy}
              onChange={(e) => {
                const enabled = e.target.checked;
                void apply(
                  "wifi.set_module",
                  { enabled: enabled ? 1 : 0 },
                  (r) => r.state.wlan?.enabled === (enabled ? 1 : 0),
                );
              }}
            />
            {state?.wlan?.band_steering_enabled != null && (
              <Switch
                label="双频合一"
                description="合并双频网络，由设备引导终端连接"
                checked={state.wlan.band_steering_enabled === 1}
                disabled={op.busy}
                onChange={(e) => {
                  const enabled = e.target.checked;
                  void apply(
                    "wifi.set_dual_band",
                    { enabled },
                    (r) =>
                      r.state.wlan?.band_steering_enabled === (enabled ? 1 : 0),
                  );
                }}
              />
            )}
            {opts?.wifi_sleep_valid && (
              <Select
                label="Wi-Fi 无连接自动休眠"
                description="所有终端断开超过设定时长后自动关闭 Wi-Fi 省电"
                maw={260}
                value={String(opts.wifi_sleep_seconds)}
                disabled={op.busy || state?.wlan?.enabled !== 1}
                data={SLEEP_OPTIONS}
                onChange={(value) => {
                  if (!value) return;
                  const seconds = Number(value);
                  void op.run(
                    async () => {
                      await api.control("sleep.set", { seconds });
                      const next = await loadWifi(api);
                      resource.setData(next);
                    },
                    { write: true, message: "Wi-Fi 自动休眠时间已更新" },
                  );
                }}
              />
            )}
          </Stack>
        </Panel>
        <SimpleGrid cols={{ base: 1, lg: 2 }}>
          {["main_2g", "main_5g"].map((section) =>
            wifi?.[section] ? (
              <WifiBand
                key={section}
                api={api}
                section={section}
                current={wifi[section]}
                moduleOn={state?.wlan?.enabled === 1}
                otherMainOn={section === "main_5g" ? main2gOn : main5gOn}
                refresh={(watch = true) => {
                  if (watch) setWatchUntil(Date.now() + 15000);
                  return resource.refresh();
                }}
              />
            ) : (
              <Panel
                key={section}
                title={section === "main_2g" ? "2.4 GHz" : "5 GHz"}
              >
                <Text size="sm" c="dimmed">
                  设备未返回该频段配置
                </Text>
              </Panel>
            ),
          )}
        </SimpleGrid>
        {["guest_2g", "guest_5g"]
          .filter((section) => wifi?.[section])
          .map((section) => (
            <Panel
              key={section}
              title={`${section === "guest_2g" ? "2.4" : "5"} GHz 访客网络`}
            >
              <Group justify="space-between">
                <Stack gap={3}>
                  <Text size="sm">{wifi[section].ssid || "未设置 SSID"}</Text>
                  <Text size="xs" c="dimmed">
                    {wifi[section].encryption || "安全模式未上报"}
                  </Text>
                </Stack>
                <Switch
                  label="启用"
                  checked={
                    state?.wlan?.enabled === 1 &&
                    String(wifi[section].disabled) === "0"
                  }
                  disabled={op.busy || state?.wlan?.enabled !== 1}
                  onChange={(e) => {
                    const enabled = e.target.checked;
                    void apply(
                      "wifi.configure",
                      { section, enabled },
                      (r) =>
                        String(r.wifi[section]?.disabled) ===
                        (enabled ? "0" : "1"),
                    );
                  }}
                />
              </Group>
            </Panel>
          ))}
      </LoadState>
    </Stack>
  );
}
function WifiBand({ api, section, current, moduleOn, otherMainOn, refresh }) {
  const { ask } = useServices(),
    op = useOperation(),
    [form, setForm] = useState(null),
    [initial, setInitial] = useState(null),
    five = section === "main_5g";
  useEffect(() => {
    if (form && changed(form, initial)) return;
    const f = {
      ssid: current.ssid ?? "",
      encryption: canonical(current.encryption ?? ""),
      key: "",
      hidden: String(current.hidden) === "1",
      maxassoc: String(current.maxassoc ?? ""),
      channel: String(current.channel || "0"),
      wireless_mode: String(current.wireless_mode ?? ""),
    };
    setForm(f);
    setInitial(f);
  }, [current]);
  const dirty = !!form && changed(form, initial);
  const modeLabels = five
    ? { "6": "Wi-Fi 5 · 802.11 a/n/ac", "8": "Wi-Fi 6 · 802.11ax" }
    : { "4": "Wi-Fi 4 · 802.11 b/g/n", "7": "Wi-Fi 6 · 802.11ax" };
  const modeOptions = [...new Set(Array.isArray(current.wireless_modes) ? current.wireless_modes : [])]
    .filter((value) => typeof value === "string" && modeLabels[value])
    .map((value) => ({ value, label: modeLabels[value] }));
  const hasModeChoice = modeOptions.length > 1 && modeOptions.some((option) => option.value === String(current.wireless_mode));
  useDirtyGuard(dirty);
  async function save(toggle) {
    await op.run(
      async () => {
        let params;
        if (toggle !== undefined) params = { section, enabled: toggle };
        else {
          if (
            !form.ssid.trim() ||
            new TextEncoder().encode(form.ssid.trim()).length > 32
          )
            throw new Error("SSID 须为 1–32 字节");
          if (
            form.key &&
            (new TextEncoder().encode(form.key).length < 8 ||
              new TextEncoder().encode(form.key).length > 63 ||
              /[\r\n]/.test(form.key))
          )
            throw new Error("密码须为 8–63 字节且不含换行");
          if (form.encryption !== "none" && !form.key && !current.key)
            throw new Error("请先填写热点密码");
          params = {
            section,
            ssid: form.ssid.trim(),
            encryption: form.encryption,
            hidden: form.hidden ? "1" : "0",
            maxassoc: String(integer(form.maxassoc, 1, 128, "最大客户端数")),
            channel: form.channel,
          };
          if (form.key) params.key = form.key;
          if (form.wireless_mode !== String(current.wireless_mode ?? "")) {
            if (!hasModeChoice || !modeOptions.some((option) => option.value === form.wireless_mode))
              throw new Error("设备无线模式能力已变化，请刷新后重试");
            params.wireless_mode = form.wireless_mode;
          }
        }
        if (toggle === false && !otherMainOn) {
          if (
            !(await ask({
              title: "关闭最后一个启用的频段？",
              body: (
                <Text size="sm">
                  2.4 GHz 与 5 GHz 主网络均关闭时，将自动联动关闭「Wi-Fi 总开关」彻底停用无线模块（不会触发 DFS 雷达检测）。
                </Text>
              ),
            }))
          )
            return null;
          await api.control("wifi.set_module", { enabled: 0 }, { timeout: 30000 });
          await refresh(true);
          const st = await api.request("/state");
          return st?.wlan?.enabled === 0;
        }
        if (
          !(await ask({
            title: `应用 ${five ? "5" : "2.4"} GHz 设置？`,
            body: (
              <Text size="sm">
                {toggle === true && !moduleOn
                  ? "Wi-Fi 总开关当前已关闭，启用此频段将同时开启 Wi-Fi 总开关。"
                  : "热点可能重启，请准备好以新配置重新连接。"}
              </Text>
            ),
          }))
        )
          return null;
        const res = await api.control("wifi.configure", params, { timeout: 45000 });
        if (res?.module_disabled) {
          await refresh(true);
          const st = await api.request("/state");
          return st?.wlan?.enabled === 0;
        }
        if (res?.module_enabled) {
          await refresh(true);
          const st = await api.request("/state");
          return st?.wlan?.enabled === 1;
        }
        const next = await api.control("wifi.status"),
          read = next[section];
        const verified =
          toggle !== undefined
            ? String(read?.disabled) === (toggle ? "0" : "1")
            : read &&
              read.ssid === params.ssid &&
              canonical(read.encryption) === canonical(params.encryption) &&
              String(read.hidden) === params.hidden &&
              String(read.maxassoc) === params.maxassoc &&
              String(read.channel || "0") === params.channel &&
              (params.wireless_mode === undefined || String(read.wireless_mode) === params.wireless_mode);
        if (verified) {
          const nextForm = { ...form, key: "" };
          setForm(nextForm);
          setInitial(nextForm);
        }
        await refresh();
        return verified;
      },
      {
        write: true,
        message: (verified) =>
          verified === null
            ? ""
            : verified
              ? "配置已回读确认，热点正在应用"
              : "修改已提交，尚未回读一致，请重新连接后刷新",
      },
    );
  }
  const input = (key, label, props = {}) => (
    <TextInput
      label={label}
      value={form?.[key] ?? ""}
      onChange={(e) => setForm((f) => ({ ...f, [key]: e.target.value }))}
      disabled={op.busy}
      {...props}
    />
  );
  let security = SECURITY;
  if (form?.encryption && !security.some((x) => x.value === form.encryption))
    security = [
      ...security,
      { value: form.encryption, label: form.encryption },
    ];
  return (
    <Panel
      title={`${five ? "5" : "2.4"} GHz 主网络`}
      right={
        <Badge size="xs" variant="light">
          {moduleOn && String(current.disabled) === "0" ? "已开启" : "已关闭"}
        </Badge>
      }
    >
      {form && (
        <Stack>
          <Switch
            label="启用此频段"
            checked={moduleOn && String(current.disabled) === "0"}
            disabled={op.busy}
            onChange={(e) => void save(e.target.checked)}
          />
          {input("ssid", "SSID")}
          {hasModeChoice && (
            <Select
              label="无线模式"
              description="同时作用于该频段的主网络和访客网络"
              data={modeOptions}
              value={form.wireless_mode}
              onChange={(value) => setForm((f) => ({ ...f, wireless_mode: value }))}
              allowDeselect={false}
              disabled={op.busy}
            />
          )}
          <Select
            label="安全模式"
            data={security}
            value={form.encryption || null}
            onChange={(v) => setForm((f) => ({ ...f, encryption: v }))}
            allowDeselect={false}
            disabled={op.busy}
          />
          {form.encryption !== "none" && (
            <PasswordInput
              label="新密码 · 留空保留"
              autoComplete="new-password"
              value={form.key}
              onChange={(e) => setForm((f) => ({ ...f, key: e.target.value }))}
              disabled={op.busy}
            />
          )}
          <SimpleGrid cols={2}>
            <Select
              label="信道"
              value={form.channel}
              allowDeselect={false}
              disabled={op.busy}
              data={[
                { value: "0", label: "自动" },
                ...(five
                  ? [36, 40, 44, 48, 149, 153, 157, 161, 165]
                  : Array.from({ length: 13 }, (_, i) => i + 1)
                ).map((n) => ({ value: String(n), label: String(n) })),
              ]}
              onChange={(v) => setForm((f) => ({ ...f, channel: v }))}
            />
            {input("maxassoc", "最大客户端 · 1–128", { inputMode: "numeric" })}
          </SimpleGrid>
          <Switch
            label="隐藏 SSID"
            checked={form.hidden}
            onChange={(e) => {
              const hidden = e.target.checked;
              setForm((f) => ({ ...f, hidden }));
            }}
            disabled={op.busy}
          />
          <Group justify="flex-end">
            <Button
              variant="default"
              disabled={op.busy || !dirty}
              onClick={() => setForm(initial)}
            >
              取消修改
            </Button>
            <Button loading={op.busy} disabled={!dirty} onClick={() => save()}>
              保存此频段
            </Button>
          </Group>
        </Stack>
      )}
    </Panel>
  );
}
