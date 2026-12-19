// Engineering reference bands, not 3GPP quality classes or throughput estimates.
// https://wiki.teltonika-networks.com/view/Mobile_Signal_Strength_Recommendations
// RSSI includes interference and depends on bandwidth: never grade it as quality.
export const SIGNAL_METRICS = {
  rsrp: { title: '参考信号功率', unit: 'dBm', range: [-156, -31], scale: [-130, -60], cuts: [-100, -90, -80], hint: '≥ −80 优秀 · ≥ −90 良好 · ≥ −100 一般 · < −100 偏弱' },
  rsrq: { title: '参考信号质量', unit: 'dB', range: [-43, 20], scale: [-25, -5], cuts: [-20, -15, -10], hint: '≥ −10 优秀 · ≥ −15 良好 · ≥ −20 一般 · < −20 偏弱' },
  sinr: { title: '信干噪比', unit: 'dB', range: [-30, 40], scale: [-10, 30], cuts: [0, 13, 20], hint: '≥ 20 优秀 · ≥ 13 良好 · ≥ 0 一般 · < 0 偏弱' },
  rssi: { title: '接收总功率', unit: 'dBm', range: [-140, -10], scale: [-120, -40], hint: '包含有用信号、干扰和噪声，受带宽影响；数值更高不代表信号质量更好。' },
};
export function signalReading(metric, raw) {
  const spec = SIGNAL_METRICS[metric];
  if (!spec || !['number', 'string'].includes(typeof raw)) return null;
  // Accept a single number with its optional unit, never extract from compound text.
  const text = String(raw).trim().replaceAll('−', '-');
  const match = text.match(/^(-?(?:\d+(?:\.\d+)?|\.\d+))\s*(dBm|dB)?$/i);
  if (!match || (match[2] && match[2].toLowerCase() !== spec.unit.toLowerCase())) return null;
  const value = Number(match[1]);
  if (!Number.isFinite(value) || value < spec.range[0] || value > spec.range[1]) return null;
  const grade = spec.cuts ? spec.cuts.filter(c => value >= c).length : null;
  return { value, grade, color: grade === null ? 'power' : ['weak', 'fair', 'good', 'excellent'][grade],
    label: grade === null ? '总功率' : ['偏弱', '一般', '良好', '优秀'][grade],
    percent: Math.min(100, Math.max(0, (value - spec.scale[0]) / (spec.scale[1] - spec.scale[0]) * 100)) };
}
export function signalMetricForLabel(label) {
  const match = String(label).match(/^(?:(?:SS|CSI)[- ]?)?(RSRP|RSRQ|SINR|SNR|RSSI)(?:\s*[（(·]|$)/i);
  return match ? (match[1].toLowerCase() === 'snr' ? 'sinr' : match[1].toLowerCase()) : null;
}
