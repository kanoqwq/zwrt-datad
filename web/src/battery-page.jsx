import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Alert,
  Badge,
  Box,
  Button,
  Card,
  Group,
  NumberInput,
  Progress,
  SegmentedControl,
  SimpleGrid,
  Stack,
  Text,
} from "@mantine/core";
import {
  BatteryCharging,
  Clock,
  Plug,
  Shield,
  TrendingDown,
  Zap,
} from "lucide-react";
import { usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { InfoGrid, Panel, notify } from "./ui.jsx";

const RANGES = [
  ["full", "自上次充满"],
  ["charge", "自上次充电"],
  ["24h", "24 小时"],
  ["7d", "7 天"],
];

const STATE_LABEL = {
  D: "使用电池",
  C: "正在充电",
  F: "已充满",
  P: "已连接电源，未充电",
};

function fmtDuration(seconds) {
  if (!Number.isFinite(seconds) || seconds < 0) return "—";
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  return `${h} 小时 ${m} 分钟`;
}

function fmtStamp(sec, short = true) {
  if (!Number.isFinite(sec) || sec <= 0) return "—";
  return new Date(sec * 1000).toLocaleString(
    "zh-CN",
    short
      ? { month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit" }
      : {
          month: "2-digit",
          day: "2-digit",
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
        },
  );
}

function fmtNum(n, digits = 1) {
  return Number.isFinite(n) ? n.toFixed(digits) : "—";
}

function stateLabel(code) {
  return STATE_LABEL[code] || "正在读取…";
}

function BatteryChart({ data }) {
  const boxRef = useRef(null);
  const svgRef = useRef(null);
  const [chartW, setChartW] = useState(900);
  const [selected, setSelected] = useState(null);

  useEffect(() => {
    const el = boxRef.current;
    if (!el) return;
    const sync = () => {
      const w = Math.round(el.getBoundingClientRect().width);
      if (w >= 280) setChartW(w);
    };
    sync();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(sync);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const pct = data?.pct ?? [];
  const mw = data?.mw ?? [];
  const temp = data?.temp ?? [];
  const st = data?.st ?? [];
  const n = pct.length;
  const t0 = data?.t0 ?? 0;
  const t1 = data?.t1 ?? 0;
  const step = Math.max(1, data?.step ?? 60);
  const span = Math.max(1, t1 - t0);

  const W = chartW;
  const TOP = 24;
  const BASE = 182;
  const PBASE = 234;
  const H = 278;

  const maxPower = useMemo(() => {
    let peak = 0;
    for (const v of mw) {
      if (Number.isFinite(v) && v > peak) peak = v;
    }
    return Math.max(1000, Math.ceil(peak / 1000) * 1000);
  }, [mw]);

  const xOf = (i) => {
    if (n <= 1) return 0;
    return Math.max(0, Math.min(W, ((i * step) / span) * W));
  };
  const yPct = (v) => BASE - (Math.max(0, Math.min(100, v)) * (BASE - TOP)) / 100;
  const yPow = (v) => PBASE - (Math.max(0, Math.min(maxPower, v)) * 36) / maxPower;

  const { pctPaths, pctAreas, powPaths, stateBands } = useMemo(() => {
    const buildSegments = (arr, yFn, withArea) => {
      const lines = [];
      const areas = [];
      let seg = [];
      const flush = () => {
        if (!seg.length) return;
        const d =
          "M" +
          seg.map(([px, py]) => `${px.toFixed(1)},${py.toFixed(1)}`).join(" L");
        lines.push(d);
        if (withArea) {
          const first = seg[0][0].toFixed(1);
          const last = seg[seg.length - 1][0].toFixed(1);
          areas.push(`${d} L${last},${BASE} L${first},${BASE} Z`);
        }
        seg = [];
      };
      for (let i = 0; i < arr.length; i++) {
        const v = arr[i];
        if (!Number.isFinite(v)) {
          flush();
          continue;
        }
        seg.push([xOf(i), yFn(v)]);
      }
      flush();
      return { lines, areas };
    };

    const pctSeg = buildSegments(pct, yPct, true);
    const powSeg = buildSegments(mw, yPow, false);

    // Coalesce adjacent same-state highlight bands for clean SVG rendering.
    const bands = [];
    for (let i = 0; i < n; i++) {
      if (!Number.isFinite(pct[i])) continue;
      const code = st[i];
      if (code !== "C" && code !== "F" && code !== "P") continue;
      const kind = code === "P" ? "plugged" : "charging";
      const x1 = xOf(i);
      const x2 = xOf(i + 1);
      const prev = bands[bands.length - 1];
      if (prev && prev.kind === kind && Math.abs(prev.x2 - x1) < 1.5) {
        prev.x2 = x2;
      } else {
        bands.push({ x1, x2, kind });
      }
    }
    return {
      pctPaths: pctSeg.lines,
      pctAreas: pctSeg.areas,
      powPaths: powSeg.lines,
      stateBands: bands,
    };
  }, [pct, mw, st, n, step, span, maxPower, W]);

  const activeIdx =
    selected != null && selected >= 0 && selected < n ? selected : null;

  const updatePointer = (clientX, clientY = 0) => {
    if (!n || !svgRef.current) return;
    const svg = svgRef.current;
    const ctm = svg.getScreenCTM?.();
    let svgX;
    if (ctm) {
      const pt = new DOMPoint(clientX, clientY).matrixTransform(ctm.inverse());
      svgX = pt.x;
    } else {
      const rect = svg.getBoundingClientRect();
      if (rect.width <= 0) return;
      svgX = ((clientX - rect.left) / rect.width) * W;
    }
    const ratio = Math.max(0, Math.min(1, svgX / W));
    const idx = Math.round((ratio * span) / step);
    setSelected(Math.max(0, Math.min(n - 1, idx)));
  };

  const tipText =
    activeIdx != null
      ? [
          fmtStamp(t0 + activeIdx * step, false),
          Number.isFinite(pct[activeIdx]) ? `${pct[activeIdx]}%` : "—",
          st[activeIdx] ? stateLabel(st[activeIdx]) : "暂无记录",
          Number.isFinite(mw[activeIdx])
            ? `${fmtNum(mw[activeIdx] / 1000, 2)} W`
            : null,
          Number.isFinite(temp[activeIdx])
            ? `${fmtNum(temp[activeIdx] / 10, 1)} °C`
            : null,
        ]
          .filter(Boolean)
          .join(" · ")
      : data?.first == null
        ? "暂无历史记录，采集后自动显示"
        : `${fmtStamp(t0, true)} — ${fmtStamp(t1, true)}（移动鼠标或左右方向键查看明细）`;

  const ticks = 4;

  return (
    <Stack gap="xs">
      <Text size="xs" c="dimmed" style={{ minHeight: 20 }}>
        {tipText}
      </Text>
      <Box ref={boxRef} style={{ width: "100%", overflowX: "hidden" }}>
        <svg
          ref={svgRef}
          viewBox={`0 0 ${W} ${H}`}
          style={{
            display: "block",
            width: "100%",
            height: H,
            touchAction: "pan-y",
            outline: "none",
            cursor: n ? "crosshair" : "default",
          }}
          tabIndex={0}
          role="img"
          aria-label="电池历史曲线"
          onPointerMove={(e) => updatePointer(e.clientX, e.clientY)}
          onPointerDown={(e) => updatePointer(e.clientX, e.clientY)}
          onPointerLeave={() => setSelected(null)}
          onKeyDown={(e) => {
            if (!n) return;
            if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
              e.preventDefault();
              const base = activeIdx ?? n - 1;
              const next = base + (e.key === "ArrowRight" ? 1 : -1);
              setSelected(Math.max(0, Math.min(n - 1, next)));
            }
          }}
        >
          {[0, 50, 100].map((v) => {
            const y = yPct(v);
            return (
              <g key={v}>
                <line
                  x1={0}
                  x2={W}
                  y1={y}
                  y2={y}
                  stroke="var(--mantine-color-default-border)"
                  strokeWidth={1}
                />
                <text
                  x={4}
                  y={y - 4}
                  fill="var(--mantine-color-dimmed)"
                  fontSize={11}
                >
                  {v}%
                </text>
              </g>
            );
          })}

          {stateBands.map((b, i) => (
            <rect
              key={i}
              x={b.x1}
              y={TOP}
              width={Math.max(1, b.x2 - b.x1)}
              height={BASE - TOP}
              fill={
                b.kind === "plugged"
                  ? "var(--mantine-color-dimmed)"
                  : "#22a474"
              }
              opacity={0.12}
            />
          ))}

          {pctAreas.map((d, i) => (
            <path key={`a-${i}`} d={d} fill="#22a474" opacity={0.14} />
          ))}
          {pctPaths.map((d, i) => (
            <path
              key={`p-${i}`}
              d={d}
              fill="none"
              stroke="#22a474"
              strokeWidth={2.2}
              strokeLinejoin="round"
              strokeLinecap="round"
            />
          ))}

          <line
            x1={0}
            x2={W}
            y1={PBASE}
            y2={PBASE}
            stroke="var(--mantine-color-default-border)"
            strokeWidth={1}
          />
          <text
            x={4}
            y={PBASE - 36}
            fill="var(--mantine-color-dimmed)"
            fontSize={11}
          >
            {fmtNum(maxPower / 1000, 1)} W
          </text>
          {powPaths.map((d, i) => (
            <path
              key={`w-${i}`}
              d={d}
              fill="none"
              stroke="#e09f24"
              strokeWidth={1.6}
              strokeLinejoin="round"
              strokeLinecap="round"
            />
          ))}

          {Array.from({ length: ticks + 1 }, (_, j) => {
            const tx = (j * W) / ticks;
            const ts = t0 + (span * j) / ticks;
            const anchor = j === 0 ? "start" : j === ticks ? "end" : "middle";
            return (
              <text
                key={j}
                x={tx}
                y={266}
                textAnchor={anchor}
                fill="var(--mantine-color-dimmed)"
                fontSize={11}
              >
                {fmtStamp(ts, true)}
              </text>
            );
          })}

          {activeIdx != null && (
            <g pointerEvents="none">
              <line
                x1={xOf(activeIdx)}
                x2={xOf(activeIdx)}
                y1={TOP}
                y2={PBASE}
                stroke="var(--mantine-color-dimmed)"
                strokeDasharray="3 3"
                strokeWidth={1.2}
              />
              {Number.isFinite(pct[activeIdx]) && (
                <circle
                  cx={xOf(activeIdx)}
                  cy={yPct(pct[activeIdx])}
                  r={4.2}
                  fill="#22a474"
                  stroke="var(--paper)"
                  strokeWidth={2}
                />
              )}
              {Number.isFinite(mw[activeIdx]) && (
                <circle
                  cx={xOf(activeIdx)}
                  cy={yPow(mw[activeIdx])}
                  r={3.2}
                  fill="#e09f24"
                  stroke="var(--paper)"
                  strokeWidth={1.6}
                />
              )}
            </g>
          )}
        </svg>
      </Box>

      <Group gap="md" wrap="wrap">
        <Group gap={6}>
          <Box
            w={10}
            h={10}
            style={{ borderRadius: 3, background: "#22a474", opacity: 0.7 }}
          />
          <Text size="xs" c="dimmed">
            正在充电或已充满
          </Text>
        </Group>
        <Group gap={6}>
          <Box
            w={10}
            h={10}
            style={{
              borderRadius: 3,
              background: "var(--mantine-color-dimmed)",
              opacity: 0.6,
            }}
          />
          <Text size="xs" c="dimmed">
            已连接电源，未充电
          </Text>
        </Group>
        <Group gap={6}>
          <Box
            w={10}
            h={10}
            style={{ borderRadius: 3, background: "#e09f24" }}
          />
          <Text size="xs" c="dimmed">
            电池放电功率
          </Text>
        </Group>
      </Group>
      <Text size="xs" c="dimmed">
        每分钟记录，保留最近 10 天；关机或缺失时段留空。功率和电流为电池净值，不是充电器输入值。
      </Text>
    </Stack>
  );
}

function StatTile({ title, icon: Icon, value, sub, progress, progressColor }) {
  return (
    <Card withBorder radius="md" padding="xs" px="sm" className="panel">
      <Stack gap={4}>
        <Group gap={6} wrap="nowrap">
          {Icon && <Icon size={13} strokeWidth={1.9} style={{ opacity: 0.7 }} />}
          <Text size="xs" c="dimmed" fw={500} truncate="end">
            {title}
          </Text>
        </Group>
        <Text fw={700} size="1.15rem" lh={1.25} truncate="end">
          {value}
        </Text>
        <Text size="xs" c="dimmed" lh={1.3} truncate="end">
          {sub}
        </Text>
        {progress != null && (
          <Progress
            value={progress}
            color={progressColor || "teal"}
            size={4}
            radius="xl"
            mt={2}
          />
        )}
      </Stack>
    </Card>
  );
}

function ChargeControlPanel({ api, ctlResource, onApplied }) {
  const ctl = ctlResource.data;
  const [mode, setMode] = useState("off");
  const [stopPct, setStopPct] = useState(80);
  const [startPct, setStartPct] = useState(70);
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!ctl || dirty) return;
    setMode(ctl.mode || "off");
    setStopPct(Number.isFinite(ctl.stop_pct) ? ctl.stop_pct : 80);
    setStartPct(Number.isFinite(ctl.start_pct) ? ctl.start_pct : 70);
  }, [ctl?.mode, ctl?.stop_pct, ctl?.start_pct, dirty]);

  if (!ctl) return null;

  const available = !!ctl.available;
  const statusBadge = !available
    ? { color: "gray", text: "当前硬件暂不支持" }
    : ctl.full_once
      ? { color: "blue", text: "正在临时充满…" }
      : ctl.bypass_active
        ? { color: "teal", text: "硬件直供电中（≈0 mA）" }
        : ctl.mode === "limit"
          ? { color: "cyan", text: `定量停充 ${ctl.start_pct}%–${ctl.stop_pct}%` }
          : ctl.mode === "bypass"
            ? { color: "teal", text: "手动直供电（待插电生效）" }
            : { color: "gray", text: "正常充电" };

  async function applyConfig(nextMode, nextStop, nextStart) {
    const s = Math.round(Number(nextStop));
    const r = Math.round(Number(nextStart));
    if (!Number.isInteger(s) || s < 50 || s > 100) {
      notify("停止充电上限须为 50–100 之间的整数", true);
      return;
    }
    if (!Number.isInteger(r) || r < 20 || r > 95) {
      notify("恢复充电下限须为 20–95 之间的整数", true);
      return;
    }
    if (r >= s) {
      notify("恢复充电下限必须低于停止充电上限", true);
      return;
    }
    setBusy(true);
    try {
      await api.control("battery.charge_control.set", {
        mode: nextMode,
        stop_pct: s,
        start_pct: r,
      });
      setDirty(false);
      notify("充电与直供电策略已应用（网页 / App / 屏幕同步生效）");
      await Promise.all([ctlResource.refresh(), onApplied?.()]);
    } catch (e) {
      notify(e.message || "充电策略应用失败", true);
    } finally {
      setBusy(false);
    }
  }

  async function toggleFullOnce(enabled) {
    setBusy(true);
    try {
      await api.control("battery.charge_control.full_once", { enabled });
      notify(enabled ? "已开启临时充满一次，充满后自动恢复原策略" : "已取消临时充满");
      await Promise.all([ctlResource.refresh(), onApplied?.()]);
    } catch (e) {
      notify(e.message || "操作失败", true);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Panel
      compact
      title="直供电与定量停充"
      icon={Shield}
      right={
        <Badge size="sm" variant="light" color={statusBadge.color}>
          {statusBadge.text}
        </Badge>
      }
    >
      {!available ? (
        <Alert color="gray" p="xs">
          当前设备未检测到可用的硬件停充节点，直供电控制已禁用。
        </Alert>
      ) : (
        <Stack gap="xs">
          <Group justify="space-between" align="center" gap="xs" wrap="wrap">
            <SegmentedControl
              size="xs"
              disabled={busy}
              value={mode}
              onChange={(val) => {
                setMode(val);
                setDirty(true);
              }}
              data={[
                { value: "off", label: "正常充电" },
                { value: "limit", label: "定量停充（直供电）" },
                { value: "bypass", label: "手动立即直供电" },
              ]}
            />

            <Group gap="xs" wrap="wrap">
              <Button
                size="xs"
                loading={busy}
                onClick={() => applyConfig(mode, stopPct, startPct)}
              >
                保存并应用
              </Button>
              {ctl.mode !== "off" && (
                <Button
                  size="xs"
                  variant="light"
                  color={ctl.full_once ? "orange" : "blue"}
                  disabled={busy}
                  onClick={() => toggleFullOnce(!ctl.full_once)}
                >
                  {ctl.full_once ? "取消临时充满" : "临时充满一次"}
                </Button>
              )}
            </Group>
          </Group>

          {mode === "limit" && (
            <Group gap="sm" align="flex-end" wrap="wrap">
              <NumberInput
                size="xs"
                w={150}
                label="停止上限（50–100%）"
                min={50}
                max={100}
                step={5}
                disabled={busy}
                value={stopPct}
                onChange={(v) => {
                  setStopPct(v === "" ? 80 : Number(v));
                  setDirty(true);
                }}
              />
              <NumberInput
                size="xs"
                w={150}
                label="恢复下限（20–95%）"
                min={20}
                max={95}
                step={5}
                disabled={busy}
                value={startPct}
                onChange={(v) => {
                  setStartPct(v === "" ? 70 : Number(v));
                  setDirty(true);
                }}
              />
              <Group gap={6} wrap="wrap" pb={2}>
                <Text size="xs" c="dimmed">
                  预设：
                </Text>
                {[
                  [60, 80],
                  [70, 80],
                  [50, 70],
                  [75, 85],
                ].map(([lo, hi]) => (
                  <Button
                    key={`${lo}-${hi}`}
                    size="compact-xs"
                    variant={
                      startPct === lo && stopPct === hi ? "filled" : "light"
                    }
                    disabled={busy}
                    onClick={() => {
                      setStartPct(lo);
                      setStopPct(hi);
                      setDirty(true);
                    }}
                  >
                    {lo}%–{hi}%
                  </Button>
                ))}
              </Group>
            </Group>
          )}

          <Text size="xs" c="dimmed">
            {mode === "bypass"
              ? "手动直供电：插电立即进入硬件旁路（USB 直接供电，电池净电流 ≈0 mA），保持当前电量不充不放，重启后自动保留。"
              : mode === "limit"
                ? "定量停充：到达上限后切入硬件直供电锁住电量；拔电降至下限以下再插电自动补电至上限，网页 / App / 屏幕同步生效。"
                : "正常充电：恢复设备默认充电策略，不做电量上限干预；切换其他模式可开启 U50 Pro 原生硬件直供电。"}
          </Text>
        </Stack>
      )}
    </Panel>
  );
}

export function BatteryPage() {
  const api = usePageApi();
  const [range, setRange] = useState("full");
  const resource = useResource(
    () => api.request(`/battery/history?range=${range}&points=240`),
    [range],
    10_000,
  );
  const ctlResource = useResource(
    () => api.request("/battery/charge-control").catch(() => null),
    [],
    10_000,
  );

  const data = resource.data;
  const cur = data?.current ?? {};
  const stats = data?.stats ?? {};
  const pct = Number.isFinite(cur.pct) ? cur.pct : null;
  const rangeLabel = RANGES.find(([k]) => k === range)?.[1] ?? "自上次充满";

  const healthPct =
    Number.isFinite(cur.charge_full_mah) &&
    Number.isFinite(cur.charge_design_mah) &&
    cur.charge_design_mah > 0
      ? Math.round((cur.charge_full_mah / cur.charge_design_mah) * 100)
      : null;

  return (
    <Stack gap="sm">
      <Group justify="space-between" wrap="wrap" gap="xs">
        <Group gap="xs">
          {data?.present && (
            <Badge
              size="sm"
              variant="light"
              color={
                cur.st === "C" || cur.st === "F"
                  ? "teal"
                  : cur.st === "P"
                    ? "gray"
                    : pct != null && pct <= 15
                      ? "red"
                      : "blue"
              }
            >
              {stateLabel(cur.st)}
            </Badge>
          )}
          {data?.now ? (
            <Text size="xs" c="dimmed">
              更新于 {fmtStamp(data.now, true)}
            </Text>
          ) : null}
        </Group>
        <RefreshButton resource={resource} />
      </Group>

      <LoadState resource={resource} />

      {data && data.present === false && (
        <Alert color="gray" title="未检测到电池">
          当前设备未上报有效电池节点，暂无法展示电池曲线。
        </Alert>
      )}

      {data?.present && (
        <>
          <SimpleGrid cols={{ base: 2, lg: 4 }} spacing="xs">
            <StatTile
              title="当前电量"
              icon={BatteryCharging}
              value={pct == null ? "—" : `${pct}%`}
              sub={
                (Number.isFinite(cur.temp)
                  ? `温度 ${fmtNum(cur.temp / 10, 1)} °C`
                  : "—") +
                (Number.isFinite(cur.raw_pct) && cur.raw_pct !== pct
                  ? ` · 原始 ${cur.raw_pct}%`
                  : "")
              }
              progress={pct == null ? 0 : Math.max(0, Math.min(100, pct))}
              progressColor={
                pct != null && pct <= 15 && !cur.online ? "red" : "teal"
              }
            />

            <StatTile
              title="充电状态"
              icon={Plug}
              value={stateLabel(cur.st)}
              sub={`${fmtNum(cur.mw == null ? null : Math.abs(cur.mw) / 1000, 2)} W · ${Number.isFinite(cur.ma) && cur.ma > 0 ? "+" : ""}${fmtNum(cur.ma, 0)} mA · ${fmtNum(cur.mv == null ? null : cur.mv / 1000, 2)} V`}
            />

            <StatTile
              title="电池使用时间"
              icon={Clock}
              value={fmtDuration(stats.on_battery_s)}
              sub={
                rangeLabel +
                (Number.isFinite(stats.used)
                  ? ` · 耗 ${stats.used}% / 充 ${stats.charged ?? 0}%`
                  : "")
              }
            />

            <StatTile
              title="预估续航"
              icon={TrendingDown}
              value={fmtDuration(data.estimate_s)}
              sub={
                cur.online
                  ? "连接电源时不估算续航"
                  : data.estimate_s == null
                    ? "放电记录不足，暂不估算"
                    : "按最近放电速度估算"
              }
            />
          </SimpleGrid>

          <ChargeControlPanel
            api={api}
            ctlResource={ctlResource}
            onApplied={resource.refresh}
          />

          <Panel
            compact
            title="电池历史曲线"
            icon={Zap}
            right={
              <Group gap={6} wrap="wrap">
                {RANGES.map(([key, label]) => (
                  <Button
                    key={key}
                    size="compact-xs"
                    variant={range === key ? "filled" : "light"}
                    onClick={() => setRange(key)}
                  >
                    {label}
                  </Button>
                ))}
              </Group>
            }
          >
            <BatteryChart data={data} />
          </Panel>

          <Panel compact title="电池健康与区间统计" icon={BatteryCharging}>
            <InfoGrid
              items={[
                [
                  "满电 / 设计容量",
                  cur.charge_full_mah && cur.charge_design_mah
                    ? `${cur.charge_full_mah} / ${cur.charge_design_mah} mAh${healthPct ? ` (${healthPct}%)` : ""}`
                    : cur.charge_full_mah
                      ? `${cur.charge_full_mah} mAh`
                      : "—",
                ],
                [
                  "循环次数 / 健康",
                  [
                    cur.cycle_count != null ? `${cur.cycle_count} 次` : null,
                    cur.health_text || null,
                  ]
                    .filter(Boolean)
                    .join(" · ") || "—",
                ],
                [
                  "充电器输入",
                  Number.isFinite(cur.chg_mv) || Number.isFinite(cur.chg_ma)
                    ? `${fmtNum(cur.chg_mv != null ? cur.chg_mv / 1000 : null, 2)} V · ${fmtNum(cur.chg_ma, 0)} mA${cur.charger_type ? ` (${cur.charger_type})` : ""}`
                    : "—",
                ],
                [
                  "平均放电功率",
                  Number.isFinite(stats.avg_mw)
                    ? `${fmtNum(stats.avg_mw / 1000, 2)} W`
                    : "—",
                ],
                [
                  "平均掉电速率",
                  Number.isFinite(stats.per_hour)
                    ? `${fmtNum(stats.per_hour, 1)} %/小时`
                    : "—",
                ],
                [
                  "区间耗能",
                  Number.isFinite(stats.energy_mwh) && stats.energy_mwh > 0
                    ? `${fmtNum(stats.energy_mwh / 1000, 2)} Wh`
                    : "—",
                ],
              ]}
            />
          </Panel>
        </>
      )}
    </Stack>
  );
}
