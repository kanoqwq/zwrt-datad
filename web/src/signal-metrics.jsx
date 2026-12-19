import React from 'react';
import { Tooltip } from '@mantine/core';
import { SIGNAL_METRICS, signalReading, signalMetricForLabel } from '../signal-metrics.js';

export function SignalValue({ metric, value, label, unit = false, decimals }) {
  const kind = metric ?? signalMetricForLabel(label);
  if (!kind) return value ?? '—';
  const reading = signalReading(kind, value);
  if (!reading && typeof value === 'string' && /[→/·,;]/.test(value)) return value;
  return <span className="radio-value" data-tone={reading?.color ?? 'unknown'} title={reading ? `${reading.label} · ${SIGNAL_METRICS[kind].hint}` : '未上报或数值无效'}>
    {reading ? (decimals === undefined ? reading.value : reading.value.toFixed(decimals)) : '—'}
    {reading && (unit || (typeof value === 'string' && /dB/i.test(value))) ? ` ${SIGNAL_METRICS[kind].unit}` : ''}
  </span>;
}
export function SignalBar({ metric, value, compact = false }) {
  const spec = SIGNAL_METRICS[metric], reading = signalReading(metric, value);
  return <div className={`radio-meter ${compact ? 'radio-meter-compact' : ''}`} data-tone={reading?.color ?? 'unknown'}>
    <div className="radio-meter-track" role={reading ? 'meter' : 'img'} aria-label={`${metric.toUpperCase()} 指示条${reading ? '' : '，未上报'}`} aria-valuemin={reading ? spec.range[0] : undefined} aria-valuemax={reading ? spec.range[1] : undefined} aria-valuenow={reading?.value} aria-valuetext={reading ? `${reading.value} ${spec.unit}，${reading.label}` : undefined}>
      <div className="radio-meter-fill" style={{ width: `${reading?.percent ?? 0}%` }}/>
    </div>
    {!compact && <div className="radio-meter-ends"><span>{metric === 'rsrp' ? '弱' : metric === 'rssi' ? '低' : '差'}</span><span>{metric === 'rsrp' ? '强' : metric === 'rssi' ? '高' : '好'}</span></div>}
  </div>;
}
export function SignalGauge({ metric, value }) {
  const spec = SIGNAL_METRICS[metric], reading = signalReading(metric, value);
  return <section className="radio-gauge" data-tone={reading?.color ?? 'unknown'} aria-label={metric.toUpperCase()}>
    <div className="radio-gauge-heading"><strong>{metric.toUpperCase()}</strong><Tooltip label={spec.hint} multiline w={280} withArrow><span className="radio-grade" tabIndex={0}>{reading?.label ?? '未上报'}</span></Tooltip></div>
    <div className="radio-gauge-value"><SignalValue metric={metric} value={value}/><span className="radio-unit">{spec.unit}</span></div>
    <div className="radio-gauge-caption">{spec.title}</div>
    <SignalBar metric={metric} value={value}/>
  </section>;
}
