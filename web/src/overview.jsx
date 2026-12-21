import { SignalBar, SignalValue } from "./signal-metrics.jsx";
import { batteryPower, batteryTone } from "../battery-metrics.js";
import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Alert,
  Badge,
  Box,
  Button,
  Card,
  Center,
  Divider,
  Group,
  Progress,
  SegmentedControl,
  SimpleGrid,
  Stack,
  Text,
  ThemeIcon,
  Tooltip,
} from "@mantine/core";
import {
  ArrowDown,
  ArrowUp,
  Battery,
  ChartNoAxesCombined,
  ChevronRight,
  Cpu,
  HardDrive,
  Monitor,
  Radio,
  Signal,
  Wifi,
} from "lucide-react";
import { display, formatBytes } from "../core.js";
import { InfoGrid, Panel, useServices } from "./ui.jsx";
import { CarrierPanel } from "./carrier-panel.jsx";
import { localizedOperator } from "../datad-models.js";
const physical = (value, lo, hi) =>
  ["number", "string"].includes(typeof value) &&
  String(value).trim() !== "" &&
  value !== null &&
  value !== undefined &&
  value !== "" &&
  Number.isFinite(Number(value)) &&
  Number(value) >= lo &&
  Number(value) <= hi
    ? Number(value)
    : undefined;
const isNr = (net) =>
  ["SA", "NR", "NR5G", "5G", "ENDC", "LTE-NSA", "NSA"].includes(
    net.type?.toUpperCase(),
  );
const cellKey = (net) =>
  `${net.type}/${net[isNr(net) ? "nr_pci" : "lte_pci"]}/${net[isNr(net) ? "nr_channel" : "lte_channel"]}`;
const batteryLabel = (raw) =>
  ({
    Discharging: "正在放电",
    Charging: "正在充电",
    Full: "已充满",
    NotCharging: "未充电",
    "Not charging": "未充电",
  })[raw] ?? raw;
function point(state) {
  const now = Date.now();
  return {
    ts: now,
    label: new Date(now).toLocaleTimeString("zh-CN", { hour12: false }),
    RSRP: physical(
      state.net?.[isNr(state.net ?? {}) ? "nr_rsrp" : "lte_rsrp"],
      -156,
      -31,
    ),
    下行: physical(state.traffic?.rx_speed, 0, 1e12),
    上行: physical(state.traffic?.tx_speed, 0, 1e12),
  };
}
function Metric({
  label,
  value,
  unit,
  subtitle,
  icon: Icon,
  color = "blue",
  primary = false,
  footer,
  signalMetric,
  batteryLevel,
}) {
  return (
    <Box className={"metric-card " + (primary ? "metric-primary" : "")}>
      <Group justify="space-between" align="flex-start">
        <Text size="xs" className="metric-label">
          {label}
        </Text>
        <ThemeIcon
          size={24}
          variant="light"
          color={color}
          radius="md"
          className="metric-icon"
        >
          <Icon size={16} strokeWidth={1.7} />
        </ThemeIcon>
      </Group>
      <Group align="baseline" gap={6} mt={8}>
        <Text fz={32} fw={650} className="metric">
          {signalMetric ? <SignalValue metric={signalMetric} value={value}/> : display(value)}
        </Text>
        <Text size="xs" className="metric-unit">
          {value === undefined ? "" : unit}
        </Text>
      </Group>
      <Group justify="space-between" mt={6} gap={8} wrap="nowrap">
        <Text fz={11} className="metric-caption" lineClamp={1}>
          {subtitle}
        </Text>
        {footer}
      </Group>
      {signalMetric && <SignalBar metric={signalMetric} value={value} compact/>}
      {batteryLevel !== undefined && <Progress className="battery-meter" value={batteryLevel} color={batteryTone(batteryLevel)} size={4} mt={11} aria-label="设备剩余电量" aria-valuetext={`${batteryLevel}%`}/>}
    </Box>
  );
}
function SummaryTile({ title, value, subtitle, action, tone, onClick }) {
  const toneColor =
    tone === "exceeded" ? "red" : tone === "warn" ? "orange" : "dimmed";
  return (
    <Box
      className={
        "overview-summary-tile" +
        (tone === "exceeded"
          ? " tile-exceeded"
          : tone === "warn"
            ? " tile-warn"
            : "")
      }
      component={onClick ? "button" : "div"}
      type={onClick ? "button" : undefined}
      onClick={onClick}
      aria-label={onClick ? `${title} · ${subtitle || action}` : undefined}
    >
      <Group justify="space-between" wrap="nowrap" gap={4}>
        <Text size="xs" c={tone ? toneColor : "dimmed"} fw={tone ? 600 : undefined}>
          {title}
        </Text>
        {onClick && <ChevronRight size={13} aria-hidden="true" />}
      </Group>
      <Text className="overview-summary-value" fw={650} c={tone === "exceeded" ? "red" : undefined}>
        {value}
      </Text>
      <Text
        fz={11}
        c={toneColor}
        fw={tone ? 600 : undefined}
        className="overview-summary-caption"
      >
        {subtitle || action}
      </Text>
    </Box>
  );
}
const TREND_WINDOW_MS = 90_000;
const TREND_TICK_MS = 30_000;

function monotonePath(pts) {
  if (!pts.length) return "";
  if (pts.length === 1) return `M${pts[0][0].toFixed(1)},${pts[0][1].toFixed(1)}`;
  const n = pts.length;
  const dx = new Array(n - 1);
  const slope = new Array(n - 1);
  for (let i = 0; i < n - 1; i++) {
    dx[i] = Math.max(0.001, pts[i + 1][0] - pts[i][0]);
    slope[i] = (pts[i + 1][1] - pts[i][1]) / dx[i];
  }
  const m = new Array(n);
  m[0] = slope[0];
  m[n - 1] = slope[n - 2];
  for (let i = 1; i < n - 1; i++) {
    if (slope[i - 1] * slope[i] <= 0) {
      m[i] = 0;
    } else {
      m[i] = (slope[i - 1] + slope[i]) / 2;
    }
  }
  for (let i = 0; i < n - 1; i++) {
    if (slope[i] === 0) {
      m[i] = 0;
      m[i + 1] = 0;
    } else {
      const a = m[i] / slope[i];
      const b = m[i + 1] / slope[i];
      const h = Math.hypot(a, b);
      if (h > 3) {
        const t = 3 / h;
        m[i] = t * a * slope[i];
        m[i + 1] = t * b * slope[i];
      }
    }
  }
  let d = `M${pts[0][0].toFixed(1)},${pts[0][1].toFixed(1)}`;
  for (let i = 0; i < n - 1; i++) {
    const step = dx[i] / 3;
    const c1x = pts[i][0] + step;
    const c1y = pts[i][1] + m[i] * step;
    const c2x = pts[i + 1][0] - step;
    const c2y = pts[i + 1][1] - m[i + 1] * step;
    d += ` C${c1x.toFixed(1)},${c1y.toFixed(1)} ${c2x.toFixed(1)},${c2y.toFixed(1)} ${pts[i + 1][0].toFixed(1)},${pts[i + 1][1].toFixed(1)}`;
  }
  return d;
}

function niceSpeedCeiling(maxBps) {
  if (!Number.isFinite(maxBps) || maxBps <= 1024) return 4096;
  const bases = [1, 2, 4, 5, 8, 10];
  const unit = Math.pow(1024, Math.floor(Math.log(maxBps) / Math.log(1024)));
  const scaled = maxBps / unit;
  for (const mag of [1, 10, 100]) {
    for (const b of bases) {
      if (b * mag >= scaled * 1.15) return b * mag * unit;
    }
  }
  return Math.ceil(scaled * 1.15) * unit;
}

function fmtShortClock(ms) {
  return new Date(ms).toLocaleTimeString("zh-CN", { hour12: false });
}

function SmoothTrendChart({ points, speed }) {
  const boxRef = useRef(null);
  const svgRef = useRef(null);
  const [chartW, setChartW] = useState(520);
  const [hoverIdx, setHoverIdx] = useState(null);
  const [frame, setFrame] = useState(() => ({
    endTs: points.length ? points[points.length - 1].ts : Date.now(),
    yMin: speed ? 0 : -130,
    yMax: speed ? 4096 : -40,
  }));

  const stateRef = useRef({
    endTs: 0,
    yMin: speed ? 0 : -130,
    yMax: speed ? 4096 : -40,
    lastRaf: 0,
  });
  const pointsRef = useRef(points);
  pointsRef.current = points;
  const speedRef = useRef(speed);
  speedRef.current = speed;

  useEffect(() => {
    const el = boxRef.current;
    if (!el) return;
    const sync = () => {
      const w = Math.round(el.getBoundingClientRect().width);
      if (w >= 200) setChartW(w);
    };
    sync();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(sync);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    // Reset Y scale immediately when switching between Speed and RSRP.
    const pts = pointsRef.current;
    const latest = pts.length ? pts[pts.length - 1].ts : Date.now();
    if (speed) {
      let peak = 0;
      for (const p of pts) {
        if (p.下行 > peak) peak = p.下行;
        if (p.上行 > peak) peak = p.上行;
      }
      stateRef.current.yMin = 0;
      stateRef.current.yMax = niceSpeedCeiling(peak);
    } else {
      const vals = pts.map((p) => p.RSRP).filter((v) => v !== undefined);
      stateRef.current.yMin = vals.length
        ? Math.max(-160, Math.floor((Math.min(...vals) - 10) / 10) * 10)
        : -130;
      stateRef.current.yMax = vals.length
        ? Math.min(-30, Math.ceil((Math.max(...vals) + 10) / 10) * 10)
        : -40;
    }
    if (!stateRef.current.endTs) {
      stateRef.current.endTs = latest;
    }
    setFrame({
      endTs: stateRef.current.endTs,
      yMin: stateRef.current.yMin,
      yMax: stateRef.current.yMax,
    });
  }, [speed]);

  useEffect(() => {
    const reduced =
      typeof window !== "undefined" &&
      window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches;
    let rafId = 0;
    const stepFrame = (now) => {
      rafId = requestAnimationFrame(stepFrame);
      if (document.hidden) {
        stateRef.current.lastRaf = now;
        return;
      }
      const pts = pointsRef.current;
      if (pts.length < 2) {
        stateRef.current.lastRaf = now;
        return;
      }
      const dt = stateRef.current.lastRaf
        ? Math.min(80, Math.max(0, now - stateRef.current.lastRaf))
        : 16;
      stateRef.current.lastRaf = now;

      const latestTs = pts[pts.length - 1].ts;
      const prevTs = pts[pts.length - 2].ts;
      const st = stateRef.current;

      if (reduced) {
        st.endTs = latestTs;
      } else if (!st.endTs || latestTs - st.endTs > 12_000 || st.endTs > latestTs + 1000) {
        st.endTs = prevTs;
      } else {
        const lag = latestTs - st.endTs;
        if (lag > 4) {
          const factor =
            lag > 4000 ? 1.45 : lag > 2400 ? 1.08 : lag < 450 ? 0.65 : 1.0;
          st.endTs = Math.min(latestTs, st.endTs + dt * factor);
        }
      }

      const winStart = st.endTs - TREND_WINDOW_MS - 6000;
      const isSpd = speedRef.current;
      let targetMin = 0;
      let targetMax = 4096;
      if (isSpd) {
        let peak = 0;
        for (const p of pts) {
          if (p.ts < winStart) continue;
          if (p.下行 > peak) peak = p.下行;
          if (p.上行 > peak) peak = p.上行;
        }
        targetMin = 0;
        targetMax = niceSpeedCeiling(peak);
      } else {
        let lo = Infinity;
        let hi = -Infinity;
        for (const p of pts) {
          if (p.ts < winStart || p.RSRP === undefined) continue;
          if (p.RSRP < lo) lo = p.RSRP;
          if (p.RSRP > hi) hi = p.RSRP;
        }
        targetMin = Number.isFinite(lo)
          ? Math.max(-160, Math.floor((lo - 10) / 10) * 10)
          : -130;
        targetMax = Number.isFinite(hi)
          ? Math.min(-30, Math.ceil((hi + 10) / 10) * 10)
          : -40;
        if (targetMax - targetMin < 20) targetMax = targetMin + 20;
      }

      const alpha = reduced ? 1 : Math.min(1, dt * 0.0085);
      st.yMin += (targetMin - st.yMin) * alpha;
      st.yMax += (targetMax - st.yMax) * alpha;
      if (Math.abs(targetMin - st.yMin) < 0.05) st.yMin = targetMin;
      if (Math.abs(targetMax - st.yMax) < 0.05) st.yMax = targetMax;

      setFrame({ endTs: st.endTs, yMin: st.yMin, yMax: st.yMax });
    };
    rafId = requestAnimationFrame(stepFrame);
    return () => cancelAnimationFrame(rafId);
  }, []);

  const PAD_L = 66;
  const PAD_R = 10;
  const PAD_T = 12;
  const PAD_B = 24;
  const H = 170;
  const W = chartW;
  const plotW = Math.max(80, W - PAD_L - PAD_R);
  const plotH = H - PAD_T - PAD_B;
  const baseY = PAD_T + plotH;

  const endTs = frame.endTs;
  const startTs = endTs - TREND_WINDOW_MS;
  const ySpan = Math.max(1, frame.yMax - frame.yMin);

  const xOfTs = (ts) => PAD_L + ((ts - startTs) / TREND_WINDOW_MS) * plotW;
  const yOfVal = (v) =>
    PAD_T +
    plotH -
    (Math.max(frame.yMin, Math.min(frame.yMax, v)) - frame.yMin) *
      (plotH / ySpan);

  const buildSeries = (key) => {
    const coords = [];
    for (const p of points) {
      if (p.ts < startTs - 12_000 || p.ts > endTs + 6000) continue;
      const v = p[key];
      if (v === undefined) continue;
      coords.push([xOfTs(p.ts), yOfVal(v)]);
    }
    if (!coords.length) return { line: "", area: "", last: null };
    const line = monotonePath(coords);
    const firstX = coords[0][0].toFixed(1);
    const lastX = coords[coords.length - 1][0].toFixed(1);
    const area = `${line} L${lastX},${baseY.toFixed(1)} L${firstX},${baseY.toFixed(1)} Z`;
    return { line, area, last: coords[coords.length - 1] };
  };

  const dl = speed ? buildSeries("下行") : buildSeries("RSRP");
  const ul = speed ? buildSeries("上行") : null;

  const yTicks = [0, 1, 2, 3].map((i) => {
    const frac = i / 3;
    const val = frame.yMin + ySpan * frac;
    return { y: PAD_T + plotH * (1 - frac), val };
  });

  const firstTick = Math.ceil(startTs / TREND_TICK_MS) * TREND_TICK_MS;
  const xTicks = [];
  for (let ts = firstTick; ts <= endTs; ts += TREND_TICK_MS) {
    const x = xOfTs(ts);
    if (x >= PAD_L + 16 && x <= W - PAD_R - 16) {
      xTicks.push({ x, label: fmtShortClock(ts) });
    }
  }

  const updateHover = (clientX, clientY = 0) => {
    const svg = svgRef.current;
    if (!svg || !points.length) return;
    const ctm = svg.getScreenCTM?.();
    let svgX;
    if (ctm) {
      svgX = new DOMPoint(clientX, clientY).matrixTransform(ctm.inverse()).x;
    } else {
      const rect = svg.getBoundingClientRect();
      if (rect.width <= 0) return;
      svgX = ((clientX - rect.left) / rect.width) * W;
    }
    const clampedX = Math.max(PAD_L, Math.min(W - PAD_R, svgX));
    const targetTs = startTs + ((clampedX - PAD_L) / plotW) * TREND_WINDOW_MS;
    let best = -1;
    let bestDist = Infinity;
    for (let i = 0; i < points.length; i++) {
      const p = points[i];
      if (p.ts < startTs - 4000 || p.ts > endTs + 4000) continue;
      const dist = Math.abs(p.ts - targetTs);
      if (dist < bestDist) {
        bestDist = dist;
        best = i;
      }
    }
    setHoverIdx(best >= 0 && bestDist <= 12_000 ? best : null);
  };

  const hovered = hoverIdx != null ? points[hoverIdx] : null;
  const hoverX = hovered ? xOfTs(hovered.ts) : null;
  const clipId = useMemo(
    () => `trend-clip-${Math.random().toString(36).slice(2, 8)}`,
    [],
  );

  return (
    <Box ref={boxRef} style={{ position: "relative", width: "100%" }}>
      {speed && (
        <Group justify="flex-end" gap={12} mb={4}>
          <Group gap={5}>
            <span
              style={{
                width: 8,
                height: 8,
                borderRadius: "50%",
                background: "#339af0",
                display: "inline-block",
              }}
            />
            <Text fz={11} c="dimmed">
              下行
            </Text>
          </Group>
          <Group gap={5}>
            <span
              style={{
                width: 8,
                height: 8,
                borderRadius: "50%",
                background: "#20c997",
                display: "inline-block",
              }}
            />
            <Text fz={11} c="dimmed">
              上行
            </Text>
          </Group>
        </Group>
      )}
      <svg
        ref={svgRef}
        viewBox={`0 0 ${W} ${H}`}
        style={{
          display: "block",
          width: "100%",
          height: H,
          touchAction: "pan-y",
          cursor: "crosshair",
          userSelect: "none",
        }}
        role="img"
        aria-label={speed ? "实时速率趋势" : "实时信号趋势"}
        onPointerMove={(e) => updateHover(e.clientX, e.clientY)}
        onPointerDown={(e) => updateHover(e.clientX, e.clientY)}
        onPointerLeave={() => setHoverIdx(null)}
      >
        <defs>
          <clipPath id={clipId}>
            <rect x={PAD_L} y={PAD_T - 4} width={plotW} height={plotH + 8} />
          </clipPath>
          <linearGradient id={`${clipId}-blue`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="#339af0" stopOpacity="0.26" />
            <stop offset="100%" stopColor="#339af0" stopOpacity="0.01" />
          </linearGradient>
          <linearGradient id={`${clipId}-teal`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="#20c997" stopOpacity="0.22" />
            <stop offset="100%" stopColor="#20c997" stopOpacity="0.01" />
          </linearGradient>
        </defs>

        {yTicks.map((t, i) => (
          <g key={i}>
            <line
              x1={PAD_L}
              x2={W - PAD_R}
              y1={t.y}
              y2={t.y}
              stroke="var(--stroke)"
              strokeDasharray={i === 0 ? undefined : "3 3"}
              strokeWidth={1}
            />
            <text
              x={PAD_L - 8}
              y={t.y + 3.5}
              textAnchor="end"
              fill="var(--subtle)"
              fontSize={10.5}
            >
              {speed
                ? t.val < 1
                  ? "0 B/s"
                  : formatBytes(t.val) + "/s"
                : `${Math.round(t.val)} dBm`}
            </text>
          </g>
        ))}

        <g clipPath={`url(#${clipId})`}>
          {xTicks.map((t) => (
            <line
              key={t.label}
              x1={t.x}
              x2={t.x}
              y1={PAD_T}
              y2={baseY}
              stroke="var(--stroke)"
              strokeOpacity={0.35}
              strokeDasharray="2 4"
              strokeWidth={1}
            />
          ))}
          {dl.area && <path d={dl.area} fill={`url(#${clipId}-blue)`} />}
          {ul?.area && <path d={ul.area} fill={`url(#${clipId}-teal)`} />}
          {dl.line && (
            <path
              d={dl.line}
              fill="none"
              stroke="#339af0"
              strokeWidth={2}
              strokeLinejoin="round"
              strokeLinecap="round"
            />
          )}
          {ul?.line && (
            <path
              d={ul.line}
              fill="none"
              stroke="#20c997"
              strokeWidth={2}
              strokeLinejoin="round"
              strokeLinecap="round"
            />
          )}
          {hovered && hoverX != null && hoverX >= PAD_L && hoverX <= W - PAD_R && (
            <g pointerEvents="none">
              <line
                x1={hoverX}
                x2={hoverX}
                y1={PAD_T}
                y2={baseY}
                stroke="var(--subtle)"
                strokeDasharray="3 3"
                strokeWidth={1.1}
              />
              {speed ? (
                <>
                  {hovered.下行 !== undefined && (
                    <circle
                      cx={hoverX}
                      cy={yOfVal(hovered.下行)}
                      r={3.8}
                      fill="#339af0"
                      stroke="var(--paper)"
                      strokeWidth={2}
                    />
                  )}
                  {hovered.上行 !== undefined && (
                    <circle
                      cx={hoverX}
                      cy={yOfVal(hovered.上行)}
                      r={3.8}
                      fill="#20c997"
                      stroke="var(--paper)"
                      strokeWidth={2}
                    />
                  )}
                </>
              ) : (
                hovered.RSRP !== undefined && (
                  <circle
                    cx={hoverX}
                    cy={yOfVal(hovered.RSRP)}
                    r={3.8}
                    fill="#339af0"
                    stroke="var(--paper)"
                    strokeWidth={2}
                  />
                )
              )}
            </g>
          )}
        </g>

        {xTicks.map((t) => (
          <text
            key={t.label}
            x={t.x}
            y={H - 6}
            textAnchor="middle"
            fill="var(--subtle)"
            fontSize={10.5}
          >
            {t.label}
          </text>
        ))}
      </svg>

      {hovered && hoverX != null && (
        <Box
          className="chart-hover-tooltip"
          style={{
            position: "absolute",
            top: speed ? 24 : 6,
            left: Math.min(Math.max(PAD_L, hoverX + 10), Math.max(PAD_L, W - 158)),
            pointerEvents: "none",
            borderRadius: 8,
            padding: "5px 9px",
            boxShadow: "0 4px 14px rgba(0,0,0,0.18)",
            fontSize: 11,
            lineHeight: 1.5,
            zIndex: 2,
          }}
        >
          <Text fz={10.5} c="dimmed" fw={500}>
            {hovered.label}
          </Text>
          {speed ? (
            <>
              <Text fz={11} style={{ color: "#339af0" }}>
                下行：{hovered.下行 !== undefined ? formatBytes(hovered.下行) + "/s" : "—"}
              </Text>
              <Text fz={11} style={{ color: "#20c997" }}>
                上行：{hovered.上行 !== undefined ? formatBytes(hovered.上行) + "/s" : "—"}
              </Text>
            </>
          ) : (
            <Text fz={11} style={{ color: "#339af0" }}>
              RSRP：{hovered.RSRP !== undefined ? `${hovered.RSRP} dBm` : "—"}
            </Text>
          )}
        </Box>
      )}
    </Box>
  );
}

function TrendPanel({ points }) {
  const { api } = useServices(),
    preferenceKey = "datad.web.trend-mode.v1:" + api.base.href;
  const [mode, setMode] = useState(() => {
      try {
        return localStorage.getItem(preferenceKey) === "signal"
          ? "signal"
          : "speed";
      } catch {
        return "speed";
      }
    }),
    speed = mode === "speed",
    samples = points.filter((p) =>
      speed
        ? p.下行 !== undefined || p.上行 !== undefined
        : p.RSRP !== undefined,
    ),
    values = samples.map((p) => p.RSRP);
  return (
    <Panel
      title={speed ? "速率趋势" : "信号趋势"}
      icon={ChartNoAxesCombined}
      collapsible
      right={
        <SegmentedControl
          size="xs"
          value={mode}
          onChange={(value) => {
            if (!["signal", "speed"].includes(value)) return;
            setMode(value);
            try {
              localStorage.setItem(preferenceKey, value);
            } catch {}
          }}
          data={[
            { value: "signal", label: "RSRP" },
            { value: "speed", label: "速率" },
          ]}
        />
      }
      className="trend-panel"
    >
      <Box className="chart-wrap">
        {samples.length >= 2 ? (
          <SmoothTrendChart points={points} speed={speed} />
        ) : (
          <Center h={170}>
            <Text size="xs" c="dimmed">
              正在积累{speed ? "速率" : "信号"}采样
            </Text>
          </Center>
        )}
      </Box>
      <Group justify="space-between" mt={12}>
        <Text fz={10} c="dimmed">
          每 3 秒采样 · 平滑实时滚动
        </Text>
        <Text fz={10} c="dimmed">
          {!speed && values.length
            ? `平均 ${(values.reduce((a, b) => a + b, 0) / values.length).toFixed(1)} dBm · `
            : ""}
          {samples.length} 个有效采样
        </Text>
      </Group>
    </Panel>
  );
}
const sum = (a, b) => (a == null || b == null ? null : Number(a) + Number(b));
function OverviewDfsAlert({ dfs, onOpenWifi }) {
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
  if (!active) return null;
  const pct =
    total && left != null ? Math.min(100, Math.max(0, ((total - left) / total) * 100)) : 0;
  return (
    <Alert
      color="orange"
      variant="light"
      icon={<Radio size={16} />}
      title={
        <Group justify="space-between" align="center" gap="xs" wrap="wrap">
          <Group gap="xs" wrap="wrap">
            <span>5GHz 热点 DFS 雷达检测中</span>
            {left != null && (
              <Badge size="sm" color="orange" variant="filled">
                剩余 {left} 秒
              </Badge>
            )}
          </Group>
          <Button size="compact-xs" variant="light" color="orange" onClick={onOpenWifi}>
            热点设置
          </Button>
        </Group>
      }
    >
      <Stack gap={6}>
        <Text size="xs">
          正在对 5GHz
          {dfs?.channel ? ` 信道 ${dfs.channel}` : ""}
          {dfs?.freq_mhz ? ` (${dfs.freq_mhz} MHz)` : ""}
          执行法规雷达检测，倒计时结束后 5GHz 热点将自动上线。
        </Text>
        {total > 0 && left != null && (
          <Progress value={pct} color="orange" size="sm" radius="xl" animated />
        )}
      </Stack>
    </Alert>
  );
}
export function OverviewPage() {
  const { api, connection, refreshTick, setOnline, navigate, observeSnapshot } =
      useServices(),
    [state, setState] = useState(connection?.snapshot ?? {}),
    [error, setError] = useState(""),
    [points, setPoints] = useState(() =>
      connection?.snapshot ? [point(connection.snapshot)] : [],
    );
  useEffect(() => {
    let alive = true,
      timer,
      lastCell = cellKey(state.net ?? {});
    const controller = new AbortController();
    async function tick() {
      if (!alive) return;
      if (!document.hidden) {
        try {
          const next = await api.request("/state", {
            signal: controller.signal,
          });
          if (alive) {
            setState(next);
            observeSnapshot?.(next);
            setError("");
            setOnline(true);
            const nextKey = cellKey(next.net ?? {}),
              changed = nextKey !== lastCell;
            setPoints((previous) => {
              const base = changed ? [] : previous;
              const nextPt = point(next);
              if (base.length && nextPt.ts <= base[base.length - 1].ts) {
                nextPt.ts = base[base.length - 1].ts + 50;
              }
              return base.concat(nextPt).slice(-64);
            });
            lastCell = nextKey;
          }
        } catch (e) {
          if (alive) {
            setError(e.message);
            setOnline(false);
          }
        }
      }
      if (alive) timer = setTimeout(tick, 3000);
    }
    void tick();
    return () => {
      alive = false;
      controller.abort();
      clearTimeout(timer);
    };
  }, [api, refreshTick]);
  const net = state.net ?? {},
    nr = isNr(net),
    nsa = ["ENDC", "LTE-NSA", "NSA"].includes(net.type?.toUpperCase()),
    prefix = nr ? "nr" : "lte",
    battery = state.battery ?? {},
    traffic = state.traffic ?? {},
    system = state.system ?? {},
    runtime = state.runtime ?? {};
  const batteryWatts = batteryPower(battery);
  const batteryPercent = physical(battery.percent, 0, 100);
  const rsrp = physical(net[`${prefix}_rsrp`], -156, -31),
    sinr = physical(net[`${prefix}_snr`], -30, 40),
    rsrq = physical(net[`${prefix}_rsrq`], -43, 20),
    cpu = physical(
      system.cpu_usage ??
        (runtime.cpu_usage_tenths === undefined
          ? undefined
          : runtime.cpu_usage_tenths / 10),
      0,
      100,
    ),
    memory = physical(
      system.mem_used_pct ??
        (runtime.memory_kb?.total > 0 && runtime.memory_kb?.available != null
          ? ((runtime.memory_kb.total - runtime.memory_kb.available) * 100) /
            runtime.memory_kb.total
          : undefined),
      0,
      100,
    );

  function serving(which) {
    const p = which === "NR" ? "nr" : "lte";
    const fields = [
      ["频段", p === "nr" ? net.nr_band : net.band],
      ["PCI", net[`${p}_pci`]],
      ["频道", net[`${p}_channel`]],
      ["带宽", net[`${p}_bw`]],
      [
        "RSRP",
        physical(net[`${p}_rsrp`], -156, -31) === undefined
          ? undefined
          : net[`${p}_rsrp`] + " dBm",
      ],
      [
        "RSRQ",
        physical(net[`${p}_rsrq`], -43, 20) === undefined
          ? undefined
          : net[`${p}_rsrq`] + " dB",
      ],
      [
        "SINR",
        physical(net[`${p}_snr`], -30, 40) === undefined
          ? undefined
          : net[`${p}_snr`] + " dB",
      ],
      ["小区 ID", net[`${p}_cell_id`]],
      ["TAC", net[`${p}_tac`]],
    ];
    return (
      <InfoGrid
        key={`${p}:${net[`${p}_cell_id`]}:${net[`${p}_channel`]}:${net[`${p}_pci`]}`}
        sensitive={["小区 ID", "TAC"]}
        cols={{ base: 2, sm: 3, lg: 5 }}
        items={fields.filter(
          ([, v], i) => i < 4 || (v !== undefined && v !== null && v !== ""),
        )}
      />
    );
  }
  function usage(title, value, Icon, color) {
    return (
      <div className="resource-row">
        <Group justify="space-between" mb={11}>
          <Group gap={8}>
            <Icon size={15} />
            <Text size="xs" c="dimmed">
              {title}
            </Text>
          </Group>
          <Text size="sm" fw={600} className="value">
            {value === undefined ? "—" : `${value.toFixed(0)}%`}
          </Text>
        </Group>
        <Progress
          value={value ?? 0}
          color={color}
          size={5}
          radius="xl"
          aria-label={title}
        />
      </div>
    );
  }
  return (
    <Stack gap={14} className="overview-page">
      <OverviewDfsAlert dfs={state?.wlan?.dfs} onOpenWifi={() => navigate("wifi")} />
      {error && (
        <Alert color="orange" title="状态暂未更新">
          {error}。以下保留上次成功读取的状态。
        </Alert>
      )}
      <Card withBorder padding={0} radius="lg" className="overview-metrics">
        <SimpleGrid cols={{ base: 2, lg: 4 }} spacing={0}>
          <Metric
            label="当前网络"
            value={net.type}
            subtitle={localizedOperator(net) || "等待驻网"}
            icon={Wifi}
            primary
            footer={
              <span className="network-mini-label">
                {display(nr ? net.nr_band : net.band)}
              </span>
            }
          />
          <Metric
            signalMetric="rsrp"
            label="参考信号功率"
            value={rsrp}
            unit="dBm"
            subtitle={`${nr ? "NR" : "LTE"} · PCI ${display(net[`${prefix}_pci`])}`}
            icon={Signal}
          />
          <Metric
            signalMetric="sinr"
            label="信噪比"
            value={sinr}
            unit="dB"
            subtitle={rsrq === undefined ? "当前服务小区" : <>RSRQ <SignalValue metric="rsrq" value={rsrq} unit/></>}
            icon={Radio}
            color="teal"
          />
          <Metric
            label="设备电量"
            value={batteryPercent}
            batteryLevel={batteryPercent}
            unit="%"
            subtitle={
              <>{({ 1: "正在充电", 2: "正在放电", 3: "未充电", 4: "已充满" }[
                battery.charging
              ] ||
              batteryLabel(battery.status) ||
              "电源状态未知")}{batteryWatts !== null && <Tooltip label="电池净功率（电池电压 × 电流），非 USB 输入功率" withArrow><span className="battery-watts" tabIndex={0}> · {Math.abs(batteryWatts).toFixed(1)} W</span></Tooltip>}</>
            }
            icon={Battery}
            color={batteryPercent === undefined ? "gray" : batteryTone(batteryPercent)}
          />
        </SimpleGrid>
      </Card>
      <div className="overview-main-grid">
        <TrendPanel points={points} />
        <section
          className="overview-summary"
          aria-label="流量、热点与 SIM 概览"
        >
          <SummaryTile
            title="今日流量"
            value={formatBytes(
              sum(traffic.today_rx_bytes, traffic.today_tx_bytes),
            )}
            tone={
              traffic.limit?.daily?.alert_level === "exceeded"
                ? "exceeded"
                : traffic.limit?.daily?.alert_level === "warn"
                  ? "warn"
                  : undefined
            }
            subtitle={(() => {
              const d = traffic.limit?.daily ?? {};
              const maxB = Number(d.limit_bytes) || 0;
              if (!d.enable || maxB <= 0) return "不限量";
              const maxText = formatBytes(maxB);
              if (d.alert_level === "exceeded") {
                return d.auto_disconnected
                  ? `已超限断网 · 限额 ${maxText}`
                  : `已超限 · 限额 ${maxText}`;
              }
              if (d.alert_level === "warn") {
                return `预警 ${Math.round(Number(d.percent) || 0)}% · 限额 ${maxText}`;
              }
              return `限额 ${maxText}`;
            })()}
            onClick={() => navigate("traffic")}
          />
          <SummaryTile
            title="本月已用"
            value={formatBytes(
              sum(traffic.month_rx_bytes, traffic.month_tx_bytes),
            )}
            tone={
              traffic.limit?.month_alert_level === "exceeded" ||
              (!traffic.limit?.month_alert_level &&
                traffic.limit?.alert_level === "exceeded")
                ? "exceeded"
                : traffic.limit?.month_alert_level === "warn" ||
                    (!traffic.limit?.month_alert_level &&
                      traffic.limit?.alert_level === "warn")
                  ? "warn"
                  : undefined
            }
            subtitle={(() => {
              const lim = traffic.limit ?? {};
              const enabled = Number(lim.enable) === 1;
              const maxB = Number(lim.limit_bytes) || 0;
              if (!enabled || maxB <= 0) return "不限量";
              const maxText = formatBytes(maxB);
              const lvl = lim.month_alert_level ?? lim.alert_level;
              if (lvl === "exceeded") {
                return lim.auto_disconnected
                  ? `已超限断网 · 限额 ${maxText}`
                  : `已超限 · 限额 ${maxText}`;
              }
              if (lvl === "warn") {
                return `预警 ${Math.round(Number(lim.percent) || 0)}% · 限额 ${maxText}`;
              }
              return `限额 ${maxText}`;
            })()}
            onClick={() =>
              navigate(
                (traffic.limit?.month_alert_level ?? traffic.limit?.alert_level) ===
                  "exceeded" ||
                  (traffic.limit?.month_alert_level ?? traffic.limit?.alert_level) ===
                    "warn"
                  ? "traffic"
                  : "usage",
              )
            }
          />
          <SummaryTile
            title="已连设备"
            value={display(state.clients?.total ?? state.clients?.wifi)}
            subtitle={
              state.clients?.wifi != null || state.clients?.lan != null
                ? `Wi-Fi ${state.clients?.wifi ?? 0} · 有线 ${state.clients?.lan ?? 0}`
                : undefined
            }
            action="设备详情"
            onClick={() => navigate("clients")}
          />
          <SummaryTile
            title="SIM 信息"
            value={
              state.sim?.current_slot == null
                ? "当前 SIM"
                : `SIM ${state.sim.current_slot}`
            }
            subtitle={localizedOperator(net) || "运营商未上报"}
          />
        </section>
        <Panel
          title="运行状态"
          icon={Cpu}
          className="resources-panel"
          right={
            <Button
              size="compact-xs"
              variant="subtle"
              onClick={() => navigate("device")}
            >
              详情
            </Button>
          }
        >
          <Stack gap={18}>
            {usage("CPU 占用", cpu, Cpu, "blue")}
            {usage("内存占用", memory, HardDrive, "teal")}
            <Divider />
            <Group justify="space-between">
              <Box>
                <Text size="xs" c="dimmed" mb={5}>
                  运行时间
                </Text>
                <Text size="sm" fw={500} className="value">
                  {system.uptime === undefined
                    ? "—"
                    : `${Math.floor(system.uptime / 3600)} 小时 ${Math.floor((system.uptime % 3600) / 60)} 分钟`}
                </Text>
              </Box>
              <Box ta="right">
                <Text size="xs" c="dimmed" mb={5}>
                  CPU 温度
                </Text>
                <Text size="sm" fw={500} className="value">
                  {system.cpu_temp === undefined
                    ? "—"
                    : `${system.cpu_temp} °C`}
                </Text>
              </Box>
            </Group>
            {(battery.bat_uv !== undefined || battery.bat_ua !== undefined) && (
              <Group justify="space-between">
                <Box>
                  <Text size="xs" c="dimmed" mb={5}>
                    电池电压
                  </Text>
                  <Text size="sm" fw={500} className="value">
                    {battery.bat_uv !== undefined &&
                    Number.isFinite(Number(battery.bat_uv))
                      ? `${(Number(battery.bat_uv) / 1e6).toFixed(2)} V`
                      : "—"}
                  </Text>
                </Box>
                <Box ta="right">
                  <Text size="xs" c="dimmed" mb={5}>
                    电池电流
                  </Text>
                  <Text size="sm" fw={500} className="value">
                    {(() => {
                      const ua = Number(battery.bat_ua);
                      if (battery.bat_ua === undefined || !Number.isFinite(ua))
                        return "—";
                      const ma = Math.round(ua / 1000);
                      return `${ma > 0 ? "+" : ""}${ma} mA`;
                    })()}
                  </Text>
                </Box>
              </Group>
            )}
          </Stack>
        </Panel>
      </div>
      <Panel
        title="当前驻网"
        icon={Radio}
        right={
          <Group gap={6}>
            <Button
              size="compact-xs"
              variant="subtle"
              onClick={() => navigate("params")}
            >
              详情
            </Button>
            <Badge variant="light" color="blue" size="sm">
              {display(net.type)}
            </Badge>
            <Badge variant="light" color="gray" size="sm">
              {nsa ? "NR / PSCell" : "PCC"}
            </Badge>
          </Group>
        }
      >
        <Stack gap={20}>
          {serving(nr ? "NR" : "LTE")}
          {nsa && (
            <>
              <Divider label="LTE 锚点 / PCC" />
              {serving("LTE")}
            </>
          )}
        </Stack>
      </Panel>
      <CarrierPanel state={state} />
      <SimpleGrid cols={{ base: 1, lg: 2 }} spacing={18}>
        <Panel title="实时流量" icon={ArrowDown}>
          <SimpleGrid cols={2} spacing="lg">
            <Box className="throughput-field">
              <Group gap={6} mb={8}>
                <ArrowDown size={13} color="var(--mantine-color-blue-5)" />
                <Text size="xs" c="dimmed">
                  下行速率
                </Text>
              </Group>
              <Text fw={600} size="lg" className="value">
                {traffic.rx_speed === undefined
                  ? "—"
                  : formatBytes(traffic.rx_speed)}
                <Text span size="xs" c="dimmed">
                  {traffic.rx_speed === undefined ? "" : " /s"}
                </Text>
              </Text>
              <Text fz={10} c="dimmed" mt={7}>
                会话接收 {formatBytes(traffic.rx_bytes)}
              </Text>
            </Box>
            <Box>
              <Group gap={6} mb={8}>
                <ArrowUp size={13} color="var(--mantine-color-teal-5)" />
                <Text size="xs" c="dimmed">
                  上行速率
                </Text>
              </Group>
              <Text fw={600} size="lg" className="value">
                {traffic.tx_speed === undefined
                  ? "—"
                  : formatBytes(traffic.tx_speed)}
                <Text span size="xs" c="dimmed">
                  {traffic.tx_speed === undefined ? "" : " /s"}
                </Text>
              </Text>
              <Text fz={10} c="dimmed" mt={7}>
                会话发送 {formatBytes(traffic.tx_bytes)}
              </Text>
            </Box>
          </SimpleGrid>
        </Panel>
        <Panel title="设备信息" icon={Monitor} collapsible>
          <InfoGrid
            cols={2}
            items={[
              ["型号", state.device?.model_name],
              ["datad", state.datad?.version],
              ["固件", state.device?.sw_version || system.sw_version],
              ["硬件", state.device?.hardware_version],
            ]}
          />
        </Panel>
      </SimpleGrid>
    </Stack>
  );
}
