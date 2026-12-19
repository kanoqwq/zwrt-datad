import React, { useEffect, useRef, useState } from "react";
import { Alert, Badge, Button, Code, Group, ScrollArea, SimpleGrid, Stack, Switch, Text } from "@mantine/core";
import { Radio, RefreshCw, RotateCcw } from "lucide-react";
import { Panel, useServices } from "./ui.jsx";
import { usePageApi } from "./hooks.jsx";

const stateLabels = { absent: "基带默认", applied: "配置已写入", other: "其他配置", backup_restored: "已恢复原配置", error: "读取失败" };
export function ModemFeaturesPage() {
  const api = usePageApi();
  const { ask, notify } = useServices();
  const alive = useRef(true);
  const lock = useRef(false);
  const [catalog, setCatalog] = useState(null);
  const [states, setStates] = useState({});
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [reboot, setReboot] = useState(false);
  useEffect(() => {
    alive.current = true;
    let cancelled = false;
    api.request("/modem-features").then(async (v) => {
      if (cancelled) return;
      setCatalog(v);
      if (v.available && v.worker?.available) await refresh();
    }).catch((e) => { if (!cancelled && e.name !== "AbortError") setError(e.message); });
    return () => { cancelled = true; alive.current = false; };
  }, [api]);
  async function refresh() {
    if (lock.current) return;
    lock.current = true; setBusy("refresh"); setError(""); setStates({});
    try {
      const reply = await api.request("/modem-features/state", { timeout: 600000 });
      if (!reply.ok || !Array.isArray(reply.items)) throw new Error("设备未返回有效的特性状态");
      setStates(Object.fromEntries(reply.items.map((item) => [item.id, item])));
    } catch (e) { if (alive.current && e.name !== "AbortError") setError(e.message); }
    finally { lock.current = false; if (alive.current) setBusy(""); }
  }
  async function change(feature, restore, all = false) {
    if (lock.current || (feature?.restore_only && !restore)) return;
    lock.current = true;
    try {
      const targets = all ? visibleItems : [feature];
      const confirmed = await ask({
        title: restore ? "恢复基带特性配置" : "写入基带特性配置",
        body: <Stack gap="sm">
          <Text size="sm">{restore ? "恢复操作前的原始内容；原本没有的配置文件会移除。已有文件若没有原始记录，将保留并提示。新增目录不会删除。" : "先备份当前内容，再写入配置并回读校验。"}完成后需要手动重启设备。</Text>
          <Alert color="orange">修改基带参数可能导致驻网、速率异常，甚至设备无法正常联网。特性方案源自「A弟」，写入后需要重启设备。</Alert>
          <ScrollArea.Autosize mah="45dvh" scrollbarSize={5}><Stack gap="sm">{targets.map((f) => <Stack key={f.id} gap={4}><Text size="sm" fw={600}>{f.label}</Text><Code style={{ overflowWrap: "anywhere" }}>{f.path}</Code>{!restore && <Text size="xs" c="dimmed">{f.hex.length / 2} 字节 · {f.hex.slice(0, 48)}{f.hex.length > 48 ? "…" : ""}</Text>}</Stack>)}</Stack></ScrollArea.Autosize>
        </Stack>,
        confirm: restore ? "确认恢复" : "确认写入", countdown: 0, danger: true, wide: true,
      });
      if (!confirmed) return;
      setBusy(all ? "all" : String(feature.id)); setError(""); setStates({});
      let committed = false;
      try {
        const reply = await api.request(`/modem-features/${restore ? "restore" : "apply"}`, { method: "POST", body: all ? { all: true } : { ids: [feature.id] }, timeout: 600000 });
        if (!reply.ok || !Array.isArray(reply.results)) throw new Error("操作结果未确认，请先刷新状态，勿直接重复写入");
        committed = true;
        if (!alive.current) return;
        setReboot(true);
        notify("配置已保存并校验，请手动重启设备");
        const current = await api.request("/modem-features/state", { timeout: 600000 });
        if (!current.ok || !Array.isArray(current.items)) throw new Error("请手动刷新当前状态");
        setStates(Object.fromEntries(current.items.map((item) => [item.id, item])));
      } catch (e) {
        if (alive.current && e.name !== "AbortError") setError(committed ? `配置已校验，但状态刷新失败：${e.message}。请手动刷新。` : `${e.message}。可能已有部分修改，请刷新状态；显示“需要恢复”时先恢复该项。`);
      }
    } finally { lock.current = false; if (alive.current) setBusy(""); }
  }
  function details(feature) {
    void ask({ title: feature.label, confirm: null, cancel: "关闭", wide: true,
      body: <Stack gap="sm"><Text size="sm">{feature.description}</Text><Text size="xs" c="dimmed">原始配置项</Text><Code style={{ overflowWrap: "anywhere" }}>{feature.key}</Code><Text size="xs" c="dimmed">EFS 路径</Text><Code style={{ overflowWrap: "anywhere" }}>{feature.path}</Code><Text size="xs" c="dimmed">写入内容 · {feature.hex.length / 2} 字节</Text><Code block style={{ overflowWrap: "anywhere", whiteSpace: "pre-wrap", maxHeight: "35dvh", overflow: "auto" }}>{feature.hex.match(/.{1,2}/g)?.join(" ")}</Code><Text size="xs" c="dimmed">特性方案源自「A弟」。</Text></Stack> });
  }
  if (!catalog) return <Alert color={error ? "red" : "blue"}>{error || "正在读取可用特性…"}</Alert>;
  if (!catalog.available) return <Alert>仅支持中兴 U50 Pro，当前设备不提供这些特性。</Alert>;
  const available = catalog.worker?.available === true;
  const visibleItems = catalog.items.filter((f) => {
    const state = states[f.id];
    return !f.restore_only || (state && (state.state !== "absent" || state.backup || state.drift || state.recovery_required));
  });
  return <Stack gap="md">
    <Alert color="orange" title="U50 Pro 基带特性">特性方案源自「A弟」。写入后需手动重启，实验项效果取决于固件；关闭时恢复原始备份或基带默认配置。</Alert>
    {!available && <Alert color="yellow">当前 datad 未包含 EFS worker，无法读取或修改。</Alert>}
    {error && <Alert color="red">{error}</Alert>}
    {reboot && <Alert color="blue">配置已保存并校验。请确认网络条件后手动重启；本页不会自动重启设备。</Alert>}
    <Group justify="space-between"><Button leftSection={<RefreshCw size={15}/>} variant="light" loading={busy === "refresh"} disabled={!!busy || !available} onClick={refresh}>刷新状态</Button><Button variant="subtle" color="orange" leftSection={<RotateCcw size={15}/>} disabled={!!busy || !available || !Object.keys(states).length} onClick={() => change(null, true, true)}>全部恢复</Button></Group>
    <SimpleGrid cols={{ base: 1, lg: 2 }} style={{ alignItems: "start" }}>{["NR RRC", "弱信号优化"].map((group) => <Panel key={group} title={group} icon={Radio}><Stack gap="md">{visibleItems.filter((f) => f.group === group).map((f) => {
      const state = states[f.id];
      return <Stack key={f.id} gap={6} style={{ paddingBottom: 12, borderBottom: "1px solid var(--mantine-color-default-border)" }}>
        <Group justify="space-between" wrap="nowrap"><Group gap={8}><Text size="sm" fw={600}>{f.label}</Text>{f.experimental_path && <Badge color="orange" size="xs">路径待验证</Badge>}{f.restore_only && <Badge color="gray" size="xs">仅恢复</Badge>}</Group>{!f.restore_only && <Switch aria-label={f.label} checked={state?.state === "applied"} disabled={!!busy || !available || !state || state.state === "error" || state.recovery_required} onChange={(e) => change(f, !e.currentTarget.checked)}/>}</Group>
        <Text size="xs" c="dimmed">{f.description}</Text>
        <Group gap={4}><Button variant="subtle" size="compact-xs" disabled={!!busy} onClick={() => details(f)}>配置详情</Button></Group>
        <Group gap={6}><Badge variant="light" color={state?.state === "error" ? "red" : "gray"}>{state ? stateLabels[state.state] || state.state : "尚未读取"}</Badge>{state?.backup && <Badge variant="light">有原始备份</Badge>}{state?.drift && <Badge color="orange">与记录不一致</Badge>}{state?.recovery_required && <Badge color="red">需要恢复</Badge>}<Button variant="subtle" size="compact-xs" disabled={!!busy || !available || !state || state.state === "error"} onClick={() => change(f, true)}>{f.restore_only ? "恢复旧配置" : "恢复此项"}</Button></Group>
        {state?.error && <Text size="xs" c="red">{state.error.message || state.error.code}</Text>}
      </Stack>;
    })}</Stack></Panel>)}</SimpleGrid>
  </Stack>;
}
