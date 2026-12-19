// /state.battery uses microvolts and signed microamps. This is battery net power,
// not USB charger input power (which also supplies the running device).
export function batteryPower(battery) {
  const values = [battery?.bat_uv, battery?.bat_ua];
  if (values.some(v => !['number', 'string'].includes(typeof v) || String(v).trim() === '')) return null;
  const [uv, ua] = values.map(Number);
  if (!Number.isFinite(uv) || !Number.isFinite(ua) || uv <= 0 || uv > 20000000 || Math.abs(ua) > 20000000) return null;
  return uv * ua / 1e12;
}
export function batteryTone(percent) {
  return percent <= 20 ? 'red' : percent <= 40 ? 'yellow' : 'teal';
}
