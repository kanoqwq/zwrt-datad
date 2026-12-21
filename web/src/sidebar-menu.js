export const SIDEBAR_PIN_STORAGE_KEY = "zwrt.sidebar.pinned.v1";
export const MAX_SIDEBAR_PINS = 5;
export const DEFAULT_SIDEBAR_PINS = ["signal", "efs", "nv"];

export const PINNABLE_PAGE_IDS = new Set([
  "wifi",
  "repeater",
  "cat",
  "nfc",
  "clients",
  "cellular",
  "apn",
  "lan",
  "ttl",
  "adblock",
  "traffic",
  "usage",
  "device",
  "cpu",
  "battery",
  "powerbank",
  "forward",
  "tasks",
  "activity",
  "recovery",
  "shell",
  "ota",
  "efs",
  "nv",
  "nms",
  "oem",
  "password",
  "devui",
  "modem-features",
  "signal",
]);

export function sanitizePinnedIds(raw) {
  if (!Array.isArray(raw)) return [...DEFAULT_SIDEBAR_PINS];
  const out = [];
  const seen = new Set();
  for (const item of raw) {
    if (typeof item !== "string") continue;
    if (!PINNABLE_PAGE_IDS.has(item) || seen.has(item)) continue;
    seen.add(item);
    out.push(item);
    if (out.length >= MAX_SIDEBAR_PINS) break;
  }
  return out;
}

export function loadPinnedIds(storage = globalThis?.localStorage) {
  try {
    const raw = storage?.getItem?.(SIDEBAR_PIN_STORAGE_KEY);
    if (raw == null) return [...DEFAULT_SIDEBAR_PINS];
    const parsed = JSON.parse(raw);
    return sanitizePinnedIds(parsed);
  } catch {
    return [...DEFAULT_SIDEBAR_PINS];
  }
}

export function savePinnedIds(ids, storage = globalThis?.localStorage) {
  const clean = sanitizePinnedIds(ids);
  try {
    storage?.setItem?.(SIDEBAR_PIN_STORAGE_KEY, JSON.stringify(clean));
  } catch {
    // Ignore storage quota or private-browsing failures.
  }
  return clean;
}

export function togglePinnedId(current, id) {
  if (!PINNABLE_PAGE_IDS.has(id)) {
    return { next: current, changed: false, reason: "invalid" };
  }
  const clean = sanitizePinnedIds(current);
  if (clean.includes(id)) {
    return {
      next: clean.filter((x) => x !== id),
      changed: true,
      reason: "removed",
    };
  }
  if (clean.length >= MAX_SIDEBAR_PINS) {
    return { next: clean, changed: false, reason: "limit" };
  }
  return { next: [...clean, id], changed: true, reason: "added" };
}

export function movePinnedId(current, fromIndex, toIndex) {
  const clean = sanitizePinnedIds(current);
  if (
    fromIndex === toIndex ||
    fromIndex < 0 ||
    toIndex < 0 ||
    fromIndex >= clean.length ||
    toIndex >= clean.length
  ) {
    return clean;
  }
  const next = [...clean];
  const [moved] = next.splice(fromIndex, 1);
  next.splice(toIndex, 0, moved);
  return next;
}
