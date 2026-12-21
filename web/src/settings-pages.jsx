import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  ActionIcon,
  Alert,
  Badge,
  Box,
  Button,
  Group,
  NavLink,
  NumberInput,
  Progress,
  Select,
  SimpleGrid,
  Stack,
  Switch,
  Table,
  Text,
  TextInput,
  Tooltip,
} from "@mantine/core";
import { BarChart } from "@mantine/charts";
import { useMediaQuery } from "@mantine/hooks";
import {
  Activity,
  Archive,
  ArrowRight,
  BatteryCharging,
  Cat,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  Cpu,
  Database,
  FileClock,
  FolderOpen,
  Globe,
  GripVertical,
  HardDrive,
  History,
  Info,
  KeyRound,
  Cable,
  MessageSquare,
  Monitor,
  Network,
  Nfc,
  Pin,
  Radio,
  RefreshCw,
  RotateCcw,
  Settings,
  Shield,
  ShieldBan,
  SlidersHorizontal,
  Terminal,
  Usb,
  Users,
  Wifi,
  Repeat,
  X,
  ChartNoAxesCombined,
} from "lucide-react";
import { display, formatBytes } from "../core.js";
import { integer, localizedOperator, serving } from "../datad-models.js";
import {
  changed,
  lanForm,
  lanPayload,
  limitBytes,
  usageRows,
} from "../settings-models.js";
import { redial } from "../network-operations.js";
import {
  useDirtyGuard,
  useOperation,
  usePageApi,
  useResource,
} from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { InfoGrid, Panel, useServices } from "./ui.jsx";
import { ConnectionPanel } from "./connection-panel.jsx";
import { ModePanel } from "./network-pages.jsx";
import {
  StaticLeasesPanel,
  staticLeaseErrorText,
} from "./static-leases-ui.jsx";

export const SETTINGS_GROUPS = [
  [
    "网络与连接",
    [
      ["wifi", "热点设置", Wifi],
      ["repeater", "Wi-Fi 中继", Repeat],
      ["cat", "养猫", Cat],
      ["nfc", "NFC 一碰连", Nfc],
      ["clients", "已连设备", Users],
      ["cellular", "蜂窝网络", Radio],
      ["apn", "APN 管理", Network],
      ["lan", "LAN / DHCP / MTU", Cable],
      ["ttl", "蜂窝 TTL 与网络性能", SlidersHorizontal],
      ["adblock", "DNS 广告过滤", ShieldBan],
      ["traffic", "流量管理", ChartNoAxesCombined],
      ["usage", "历史流量统计", History],
    ],
  ],
  [
    "设备与自动化",
    [
      ["device", "设备信息", Info],
      ["cpu", "CPU 与温控管理", Cpu],
      ["battery", "电池监控与曲线", BatteryCharging],
      ["powerbank", "USB-A 供电管理", Usb],
      ["forward", "短信转发", MessageSquare],
      ["tasks", "定时任务", FileClock],
      ["activity", "通知与执行记录", History],
      ["recovery", "断网自动恢复", RefreshCw],
    ],
  ],
  [
    "管理工具",
    [
      ["shell", "Root Shell", Terminal],
      ["ota", "datad 更新", HardDrive],
      ["backup", "配置备份与恢复", Archive],
      ["efs", "EFS 管理器", FolderOpen],
      ["nv", "NV 工具", Database],
      ["nms", "NMS 远程管理", Globe],
      ["oem", "官方后台避让", Shield],
      ["password", "修改后台密码", KeyRound],
      ["devui", "屏幕 UI (DevUI)", Monitor],
      ["modem-features", "基带特性 · U50 Pro", Radio],
      ["signal", "信令分析", Activity],
    ],
  ],
];
const SETTINGS_ITEM_BY_ID = Object.fromEntries(
  SETTINGS_GROUPS.flatMap(([, items]) =>
    items.map(([id, label, Icon]) => [id, { id, label, Icon }]),
  ),
);

function PinnedNavRow({
  item,
  index,
  total,
  singleCol,
  dragging,
  dragOffset,
  onDragStart,
  onNavigate,
  onMove,
  onRemove,
}) {
  const { id, label, Icon } = item;
  const PrevIcon = singleCol ? ChevronUp : ChevronLeft;
  const NextIcon = singleCol ? ChevronDown : ChevronRight;
  const prevTip = singleCol ? "上移" : "前移";
  const nextTip = singleCol ? "下移" : "后移";
  return (
    <li
      data-pin-id={id}
      className={"pin-row" + (dragging ? " is-dragging" : "")}
      style={
        dragging
          ? {
              zIndex: 20,
              transform: `translate3d(${dragOffset.x}px, ${dragOffset.y}px, 0) scale(1.02)`,
            }
          : undefined
      }
    >
      <div
        className="pin-row-handle"
        role="button"
        tabIndex={0}
        aria-label={`按住拖动排序：${label}`}
        title="按住拖动排序（支持跨行与触屏）"
        onPointerDown={(e) => onDragStart(e, id)}
      >
        <GripVertical size={15} />
      </div>
      <span className="pin-row-index">{index + 1}</span>
      <button
        type="button"
        className="pin-row-main"
        onClick={() => onNavigate(id)}
      >
        <Icon size={15} style={{ flexShrink: 0 }} />
        <Text size="xs" fw={500} truncate>
          {label}
        </Text>
      </button>
      <Group gap={2} wrap="nowrap" className="pin-row-actions">
        <Tooltip label={prevTip} openDelay={300}>
          <ActionIcon
            size="sm"
            variant="subtle"
            color="gray"
            disabled={index === 0}
            aria-label={`${prevTip} ${label}`}
            onClick={() => onMove(id, -1)}
          >
            <PrevIcon size={14} />
          </ActionIcon>
        </Tooltip>
        <Tooltip label={nextTip} openDelay={300}>
          <ActionIcon
            size="sm"
            variant="subtle"
            color="gray"
            disabled={index === total - 1}
            aria-label={`${nextTip} ${label}`}
            onClick={() => onMove(id, 1)}
          >
            <NextIcon size={14} />
          </ActionIcon>
        </Tooltip>
        <Tooltip label="移除" openDelay={300}>
          <ActionIcon
            size="sm"
            variant="subtle"
            color="gray"
            aria-label={`移除 ${label}`}
            onClick={(e) => onRemove(e, id, label)}
          >
            <X size={14} />
          </ActionIcon>
        </Tooltip>
      </Group>
    </li>
  );
}

export function SettingsPage() {
  const {
    navigate,
    connection,
    notify,
    pinnedNav = [],
    maxPinnedNav = 5,
    togglePinnedNav,
    movePinnedNav,
    reorderPinnedNav,
    resetPinnedNav,
  } = useServices();
  const isNarrow = useMediaQuery("(max-width: 34em)");
  const pinListRef = useRef(null);
  const dragRef = useRef(null);
  const prevSlotsRef = useRef(new Map());
  const visibleIdsRef = useRef([]);
  const reorderRef = useRef(reorderPinnedNav);
  reorderRef.current = reorderPinnedNav;
  const [dragState, setDragState] = useState({ id: null, x: 0, y: 0 });
  const controls = connection?.capabilities?.controls ?? [];
  const hasDevui = controls.includes("devui.status");
  const hasPowerbank = controls.includes("powerbank.status");
  const hasNfc =
    controls.includes("device.options.status") && controls.includes("nfc.set");

  const visiblePinned = pinnedNav
    .filter(
      (id) =>
        (id !== "devui" || hasDevui) &&
        (id !== "modem-features" || hasDevui) &&
        (id !== "powerbank" || hasPowerbank) &&
        (id !== "nfc" || hasNfc),
    )
    .map((id) => SETTINGS_ITEM_BY_ID[id])
    .filter(Boolean);
  const visibleIds = visiblePinned.map((x) => x.id);
  const visibleKey = visibleIds.join(",");
  visibleIdsRef.current = visibleIds;
  const full = pinnedNav.length >= maxPinnedNav;

  // Smooth FLIP compositor animation on sibling cards whenever order changes (drag, arrows, reset)
  useLayoutEffect(() => {
    const listEl = pinListRef.current;
    if (!listEl) {
      prevSlotsRef.current.clear();
      return;
    }
    const prev = prevSlotsRef.current;
    const next = new Map();
    const reduceMotion =
      typeof window !== "undefined" &&
      window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches;
    const activeDrag = dragRef.current;
    const gridRect = activeDrag ? listEl.getBoundingClientRect() : null;

    for (const el of listEl.querySelectorAll("[data-pin-id]")) {
      const id = el.getAttribute("data-pin-id");
      if (!id) continue;
      const curLeft = el.offsetLeft;
      const curTop = el.offsetTop;
      next.set(id, { left: curLeft, top: curTop });

      if (activeDrag && id === activeDrag.id && gridRect) {
        const dx = Math.round(activeDrag.targetLeft - (gridRect.left + curLeft));
        const dy = Math.round(activeDrag.targetTop - (gridRect.top + curTop));
        activeDrag.lastDx = dx;
        activeDrag.lastDy = dy;
        setDragState({ id, x: dx, y: dy });
        continue;
      }

      const old = prev.get(id);
      if (!reduceMotion && old && typeof el.animate === "function") {
        const dx = old.left - curLeft;
        const dy = old.top - curTop;
        if (Math.abs(dx) > 1 || Math.abs(dy) > 1) {
          el.animate(
            [
              { transform: `translate3d(${dx}px, ${dy}px, 0)` },
              { transform: "translate3d(0, 0, 0)" },
            ],
            { duration: 240, easing: "cubic-bezier(0.22, 1, 0.36, 1)" },
          );
        }
      }
    }
    prevSlotsRef.current = next;
  }, [visibleKey]);

  function stopDrag() {
    const cur = dragRef.current;
    if (!cur) return;
    cur.cleanup?.();
    const { id, lastDx, lastDy } = cur;
    dragRef.current = null;
    setDragState({ id: null, x: 0, y: 0 });
    const listEl = pinListRef.current;
    const reduceMotion =
      typeof window !== "undefined" &&
      window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches;
    if (
      !reduceMotion &&
      listEl &&
      (Math.abs(lastDx) > 1 || Math.abs(lastDy) > 1)
    ) {
      const el = listEl.querySelector(`[data-pin-id="${CSS.escape(id)}"]`);
      if (el && typeof el.animate === "function") {
        el.animate(
          [
            {
              transform: `translate3d(${lastDx}px, ${lastDy}px, 0) scale(1.02)`,
            },
            { transform: "translate3d(0, 0, 0) scale(1)" },
          ],
          { duration: 210, easing: "cubic-bezier(0.22, 1, 0.36, 1)" },
        );
      }
    }
  }

  useEffect(() => {
    return () => {
      dragRef.current?.cleanup?.();
      dragRef.current = null;
    };
  }, []);

  function handleDragStart(e, id) {
    if (e.button !== 0 && e.pointerType === "mouse") return;
    e.preventDefault();
    stopDrag();

    const container = pinListRef.current;
    const card = e.currentTarget.closest("[data-pin-id]");
    if (!container || !card) return;
    const cardRect = card.getBoundingClientRect();

    // Snapshot latest layout slots right before drag starts (in case viewport resized)
    const slots = new Map();
    for (const el of container.querySelectorAll("[data-pin-id]")) {
      const pid = el.getAttribute("data-pin-id");
      if (pid) slots.set(pid, { left: el.offsetLeft, top: el.offsetTop });
    }
    prevSlotsRef.current = slots;

    const state = {
      id,
      pointerId: e.pointerId,
      grabOffsetX: e.clientX - cardRect.left,
      grabOffsetY: e.clientY - cardRect.top,
      cardWidth: cardRect.width,
      cardHeight: cardRect.height,
      targetLeft: cardRect.left,
      targetTop: cardRect.top,
      lastDx: 0,
      lastDy: 0,
      lastSwapAt: 0,
      cleanup: null,
    };

    const onMove = (ev) => {
      const cur = dragRef.current;
      if (!cur || cur.pointerId !== ev.pointerId) return;
      // Failsafe: if left mouse button was released outside viewport, never stick to cursor
      if (ev.pointerType === "mouse" && (ev.buttons & 1) === 0) {
        stopDrag();
        return;
      }
      const listEl = pinListRef.current;
      if (!listEl) {
        stopDrag();
        return;
      }
      const gridRect = listEl.getBoundingClientRect();
      const pad = 8;
      const minLeft = gridRect.left - pad;
      const maxLeft = Math.max(minLeft, gridRect.right - cur.cardWidth + pad);
      const minTop = gridRect.top - pad;
      const maxTop = Math.max(minTop, gridRect.bottom - cur.cardHeight + pad);
      const targetLeft = Math.max(
        minLeft,
        Math.min(maxLeft, ev.clientX - cur.grabOffsetX),
      );
      const targetTop = Math.max(
        minTop,
        Math.min(maxTop, ev.clientY - cur.grabOffsetY),
      );
      cur.targetLeft = targetLeft;
      cur.targetTop = targetTop;

      const centerX = targetLeft + cur.cardWidth / 2;
      const centerY = targetTop + cur.cardHeight / 2;
      const now = performance.now();
      if (now - cur.lastSwapAt > 110) {
        const nodes = listEl.querySelectorAll("[data-pin-id]");
        for (const el of nodes) {
          const targetId = el.getAttribute("data-pin-id");
          if (!targetId || targetId === cur.id) continue;
          const slotLeft = gridRect.left + el.offsetLeft;
          const slotTop = gridRect.top + el.offsetTop;
          const slotRight = slotLeft + el.offsetWidth;
          const slotBottom = slotTop + el.offsetHeight;
          if (
            centerX >= slotLeft &&
            centerX <= slotRight &&
            centerY >= slotTop &&
            centerY <= slotBottom
          ) {
            const ids = visibleIdsRef.current;
            const from = ids.indexOf(cur.id);
            const to = ids.indexOf(targetId);
            if (from >= 0 && to >= 0 && from !== to) {
              const next = [...ids];
              const [moved] = next.splice(from, 1);
              next.splice(to, 0, moved);
              cur.lastSwapAt = now;
              visibleIdsRef.current = next;
              reorderRef.current?.(next);
            }
            break;
          }
        }
      }

      const activeCard = listEl.querySelector(
        `[data-pin-id="${CSS.escape(cur.id)}"]`,
      );
      if (!activeCard) return;
      const dx = Math.round(targetLeft - (gridRect.left + activeCard.offsetLeft));
      const dy = Math.round(targetTop - (gridRect.top + activeCard.offsetTop));
      cur.lastDx = dx;
      cur.lastDy = dy;
      setDragState({ id: cur.id, x: dx, y: dy });
    };

    const onEnd = (ev) => {
      if (ev.pointerId != null && ev.pointerId !== state.pointerId) return;
      stopDrag();
    };

    window.addEventListener("pointermove", onMove, { passive: true });
    window.addEventListener("pointerup", onEnd);
    window.addEventListener("pointercancel", onEnd);
    window.addEventListener("blur", stopDrag);
    state.cleanup = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onEnd);
      window.removeEventListener("pointercancel", onEnd);
      window.removeEventListener("blur", stopDrag);
    };
    dragRef.current = state;
    setDragState({ id, x: 0, y: 0 });
  }

  function handleTogglePin(e, id, label) {
    e.stopPropagation();
    if (!togglePinnedNav) return;
    const res = togglePinnedNav(id);
    if (res.reason === "added") {
      notify?.(`已将「${label}」固定到左侧菜单`);
    } else if (res.reason === "removed") {
      notify?.(`已从左侧菜单移除「${label}」`);
    } else if (res.reason === "limit") {
      notify?.(`左侧菜单最多固定 ${maxPinnedNav} 项，请先移除一项`, true);
    }
  }

  function handleMoveById(id, delta) {
    if (!movePinnedNav) return;
    const from = pinnedNav.indexOf(id);
    if (from < 0) return;
    const visPos = visiblePinned.findIndex((x) => x.id === id);
    const targetItem = visiblePinned[visPos + delta];
    if (!targetItem) return;
    const to = pinnedNav.indexOf(targetItem.id);
    if (to >= 0) movePinnedNav(from, to);
  }

  return (
    <Stack>
      <ConnectionPanel />
      <Panel
        title="左侧菜单快捷项"
        icon={Pin}
        className="pin-shortcuts-panel"
        right={
          <Group gap={6} wrap="nowrap">
            <Badge
              variant="light"
              color={full ? "brand" : "gray"}
              size="sm"
            >
              {visiblePinned.length} / {maxPinnedNav}
            </Badge>
            <Button
              size="compact-xs"
              variant="subtle"
              color="gray"
              leftSection={<RotateCcw size={12} />}
              onClick={() => {
                resetPinnedNav?.();
                notify?.("已恢复默认左侧快捷菜单");
              }}
            >
              恢复默认
            </Button>
          </Group>
        }
      >
        <Text size="xs" c="dimmed" mb="sm">
          可从下方任意设置项中挑选最多 {maxPinnedNav}{" "}
          个固定到左侧菜单，按住手柄可任意拖拽排序（自适应列数，支持跨行与触屏），也可用箭头微调；「设置」始终在菜单最底部。
        </Text>
        {visiblePinned.length === 0 ? (
          <Text size="xs" c="dimmed" py={6}>
            暂未固定快捷项，点击下方任意功能右侧的图钉按钮即可加入左侧菜单。
          </Text>
        ) : (
          <ul ref={pinListRef} className="pin-list-grid">
            {visiblePinned.map((item, idx) => (
              <PinnedNavRow
                key={item.id}
                item={item}
                index={idx}
                total={visiblePinned.length}
                singleCol={Boolean(isNarrow)}
                dragging={dragState.id === item.id}
                dragOffset={dragState}
                onDragStart={handleDragStart}
                onNavigate={navigate}
                onMove={handleMoveById}
                onRemove={handleTogglePin}
              />
            ))}
          </ul>
        )}
      </Panel>
      <SimpleGrid cols={{ base: 1, lg: 3 }}>
        {SETTINGS_GROUPS.map(([title, items]) => (
          <Panel key={title} title={title} icon={Settings}>
            <Stack gap={3}>
              {items
                .filter(
                  ([id]) =>
                    (id !== "devui" || hasDevui) &&
                    (id !== "modem-features" || hasDevui) &&
                    (id !== "powerbank" || hasPowerbank) &&
                    (id !== "nfc" || hasNfc),
                )
                .map(([id, label, Icon]) => {
                  const pinned = pinnedNav.includes(id);
                  const pinTip = pinned
                    ? "从左侧菜单移除"
                    : full
                      ? `已达 ${maxPinnedNav} 个上限`
                      : "固定到左侧菜单";
                  return (
                    <Group
                      key={id}
                      gap={6}
                      wrap="nowrap"
                      className="settings-entry-row"
                    >
                      <NavLink
                        label={label}
                        leftSection={<Icon size={17} />}
                        rightSection={<ArrowRight size={14} />}
                        onClick={() => navigate(id)}
                        className="settings-entry"
                        style={{ flex: 1, minWidth: 0 }}
                      />
                      <Tooltip label={pinTip} openDelay={250}>
                        <ActionIcon
                          size="md"
                          variant={pinned ? "light" : "subtle"}
                          color={pinned ? "blue" : "gray"}
                          className={
                            "settings-pin-btn" + (pinned ? " pinned" : "")
                          }
                          aria-label={`${pinTip}：${label}`}
                          onClick={(e) => handleTogglePin(e, id, label)}
                        >
                          <Pin size={15} />
                        </ActionIcon>
                      </Tooltip>
                    </Group>
                  );
                })}
            </Stack>
          </Panel>
        ))}
      </SimpleGrid>
    </Stack>
  );
}
export function CellularPage() {
  const api = usePageApi(),
    { ask } = useServices(),
    op = useOperation(),
    resource = useResource(() => api.request("/state"));
  async function reconnect() {
    if (
      await ask({
        title: "重新拨号？",
        body: <Text size="sm">数据连接会短暂中断，随后尝试重新连接一次。</Text>,
      })
    )
      await op.run(
        async () => {
          await api.transaction("network", (tx) => redial(tx, 5000));
          await resource.refresh();
        },
        { write: true, message: "已提交重新连接，请以驻网和连接状态为准" },
      );
  }
  return (
    <Stack>
      <LoadState resource={resource}>
        <ModePanel resource={resource} api={api} operation={op} />
        <Panel title="数据连接">
          <InfoGrid
            items={[
              ["当前状态", resource.data?.net?.wan_status],
              ["SIM 卡槽", resource.data?.sim?.current_slot],
              ["SIM 状态", resource.data?.sim?.state],
              ["当前驻网", resource.data?.net?.type],
            ]}
          />
          <Group mt="lg">
            <Button variant="light" loading={op.busy} onClick={reconnect}>
              重新拨号
            </Button>
            <RefreshButton resource={resource} disabled={op.busy} />
          </Group>
        </Panel>
      </LoadState>
    </Stack>
  );
}
export function LanPage() {
  const api = usePageApi(),
    { ask } = useServices(),
    op = useOperation(),
    resource = useResource(() => api.request("/lan")),
    leasesResource = useResource(() =>
      api.request("/lan/static-leases").catch(() => null),
    ),
    [leasesData, setLeasesData] = useState(null),
    [form, setForm] = useState(null),
    [initial, setInitial] = useState(null);
  useEffect(() => {
    if (leasesResource.data) setLeasesData(leasesResource.data);
  }, [leasesResource.data]);
  useEffect(() => {
    if (resource.data) {
      const f = lanForm(resource.data);
      setForm(f);
      setInitial(f);
    }
  }, [resource.data]);
  const dirty = !!form && changed(form, initial);
  useDirtyGuard(dirty);
  const setting = resource.data;
  async function saveStaticLease(payload) {
    let saved = null;
    await op.run(
      async () => {
        const res = await api.request("/lan/static-leases", {
          method: "POST",
          body: payload,
        });
        if (res?.error) throw new Error(staticLeaseErrorText(res.error));
        saved = res;
        setLeasesData(res);
        return res;
      },
      {
        write: true,
        message: () => `已绑定 ${payload.mac.toLowerCase()} → ${payload.ip}（重连后生效）`,
      },
    );
    if (!saved) throw new Error("保存失败");
  }
  async function removeStaticLease(mac) {
    const ok = await ask({
      title: "解除固定 IP 绑定？",
      body: (
        <Text size="sm">
          解除 {mac} 的静态地址分配后，该设备下次重新连接将恢复动态 DHCP 分配。
        </Text>
      ),
    });
    if (!ok) return;
    await op.run(
      async () => {
        const res = await api.request("/lan/static-leases/remove", {
          method: "POST",
          body: { mac },
        });
        if (res?.error) throw new Error(staticLeaseErrorText(res.error));
        setLeasesData(res);
        return res;
      },
      { write: true, message: () => "已解除固定 IP 绑定" },
    );
  }
  async function save(mtuOnly) {
    let payload;
    try {
      payload = mtuOnly
        ? {
            mtu: integer(
              form.mtu,
              setting.mtu_min ?? 576,
              setting.mtu_max ?? 1500,
              "MTU",
            ),
          }
        : lanPayload(setting, form);
    } catch (e) {
      await op.run(() => {
        throw e;
      });
      return;
    }
    if (
      !(await ask({
        title: mtuOnly ? "保存 MTU？" : "保存 LAN 设置？",
        body: (
          <Stack>
            <Text size="sm">
              {mtuOnly
                ? `MTU → ${payload.mtu}`
                : `网关 ${payload.ip} · DHCP ${payload.dhcp_enabled ? "开启" : "关闭"}`}
            </Text>
            <Text size="sm">
              修改可能断开当前连接。关闭 DHCP 后，终端可能需要手动配置地址。
            </Text>
          </Stack>
        ),
      }))
    )
      return;
    await op.run(
      async () => {
        const result = await api.request(mtuOnly ? "/lan/mtu" : "/lan", {
          method: "POST",
          body: payload,
          timeout: 45000,
        });
        if (!result.settings || typeof result.verified !== "boolean")
          throw new Error("修改结果未确认，请重新连接后读取配置");
        const next = lanForm(result.settings);
        setInitial(next);
        setForm((old) =>
          mtuOnly ? { ...old, mtu: next.mtu } : { ...next, mtu: old.mtu },
        );
        if (!mtuOnly) void leasesResource.refresh();
        return result;
      },
      {
        write: true,
        message: (r) =>
          r.verified
            ? r.changed === false
              ? "配置未变化"
              : "已保存并回读确认"
            : "修改已提交，回读尚未一致，请重新读取",
      },
    );
  }
  const field = (k, label, readonly = false) => (
    <TextInput
      label={label}
      value={form?.[k] ?? ""}
      readOnly={readonly}
      disabled={op.busy}
      onChange={(e) => setForm((f) => ({ ...f, [k]: e.target.value }))}
    />
  );
  return (
    <Stack>
      <LoadState resource={resource}>
        {setting?.supported && form ? (
          <>
            <Panel
              title="网关与地址分配"
              icon={Cable}
              right={
                <RefreshButton
                  resource={resource}
                  disabled={op.busy || dirty}
                />
              }
            >
              <Stack>
                <SimpleGrid cols={{ base: 1, sm: 2 }}>
                  {field("ip", "网关地址", !setting.address_writable)}
                  {field("netmask", "子网掩码", !setting.address_writable)}
                </SimpleGrid>
                {!setting.address_writable && (
                  <Text size="xs" c="dimmed">
                    此设备的网关与掩码只读
                  </Text>
                )}
                <Switch
                  label="DHCP 自动分配"
                  checked={form.dhcp_enabled}
                  disabled={op.busy || setting.dhcp_enabled == null}
                  onChange={(e) =>
                    setForm((f) => ({ ...f, dhcp_enabled: e.target.checked }))
                  }
                />
                {form.dhcp_enabled && (
                  <SimpleGrid cols={{ base: 1, sm: 3 }}>
                    {field("dhcp_start", "起始地址")}
                    {field("dhcp_end", "结束地址")}
                    {field("hours", "租期 · 小时")}
                  </SimpleGrid>
                )}
                <Group justify="flex-end">
                  <Button
                    loading={op.busy}
                    disabled={setting.dhcp_enabled == null || !dirty}
                    onClick={() => save(false)}
                  >
                    保存 LAN 设置
                  </Button>
                </Group>
              </Stack>
            </Panel>
            <Panel title="网络 MTU">
              <Group align="end">
                {field(
                  "mtu",
                  `MTU · ${setting.mtu_min ?? 576}–${setting.mtu_max ?? 1500}`,
                )}
                <Button
                  loading={op.busy}
                  disabled={form.mtu === initial?.mtu}
                  onClick={() => save(true)}
                >
                  保存 MTU
                </Button>
              </Group>
            </Panel>
            <StaticLeasesPanel
              data={leasesData ?? leasesResource.data}
              busy={op.busy}
              onSave={saveStaticLease}
              onRemove={removeStaticLease}
            />
          </>
        ) : (
          <Alert color="orange">设备尚未提供 LAN 配置</Alert>
        )}
      </LoadState>
    </Stack>
  );
}
export function UsagePage() {
  const api = usePageApi(),
    resource = useResource(() => api.request("/traffic/history")),
    [start, setStart] = useState(""),
    [end, setEnd] = useState(""),
    [preset, setPreset] = useState("month");
  function range(key, history = resource.data) {
    const today = history?.device_date ?? new Date().toISOString().slice(0, 10),
      date = new Date(today + "T00:00:00Z");
    setEnd(today);
    if (key === "month") date.setUTCDate(1);
    else date.setUTCDate(date.getUTCDate() - Number(key) + 1);
    setStart(date.toISOString().slice(0, 10));
    setPreset(key);
  }
  useEffect(() => {
    if (resource.data && preset) range(preset, resource.data);
  }, [resource.data]);
  let rows = [],
    error = "";
  try {
    if (start && end && resource.data)
      rows = usageRows(resource.data, start, end);
  } catch (e) {
    error = e.message;
  }
  return (
    <LoadState resource={resource}>
      <Stack>
        <Panel
          title="时间范围"
          icon={History}
          right={<RefreshButton resource={resource} />}
        >
          <Stack>
            <SimpleGrid cols={{ base: 1, sm: 2 }}>
              <TextInput
                type="date"
                label="开始"
                value={start}
                onChange={(e) => {
                  setStart(e.target.value);
                  setPreset("");
                }}
              />
              <TextInput
                type="date"
                label="结束"
                value={end}
                onChange={(e) => {
                  setEnd(e.target.value);
                  setPreset("");
                }}
              />
            </SimpleGrid>
            <Group>
              {[
                ["7", "近 7 天"],
                ["30", "近 30 天"],
                ["month", "本月"],
              ].map(([key, label]) => (
                <Button
                  key={key}
                  variant={preset === key ? "light" : "default"}
                  size="xs"
                  onClick={() => range(key)}
                >
                  {label}
                </Button>
              ))}
            </Group>
            {error ? (
              <Alert color="red">{error}</Alert>
            ) : (
              <>
                <Text fz={26} fw={600}>
                  {rows.length
                    ? formatBytes(rows.reduce((s, d) => s + Number(d.bytes), 0))
                    : "—"}
                </Text>
                <Text size="xs" c="dimmed">
                  {rows.length} 天记录 ·
                  上传与下载合计；按设备日期统计，缺失日期不补零。
                </Text>
              </>
            )}
            <Text size="xs" c="dimmed">
              最早记录 {resource.data?.oldest_date || "未上报"} · 每{" "}
              {Number(resource.data?.sample_interval_seconds ?? 300) / 60}{" "}
              分钟采样
            </Text>
          </Stack>
        </Panel>
        <Panel title="按日用量">
          {rows.length ? (
            <Stack>
              <BarChart
                h={230}
                data={rows.map((d) => ({
                  ...d,
                  MiB: Number(d.bytes) / 1048576,
                }))}
                dataKey="date"
                series={[{ name: "MiB", color: "blue.6" }]}
                valueFormatter={(n) => formatBytes(n * 1048576)}
                withLegend={false}
              />
              <Table fz="sm">
                <Table.Tbody>
                  {rows
                    .slice()
                    .reverse()
                    .map((d) => (
                      <Table.Tr key={d.date}>
                        <Table.Td>
                          {d.date}
                          {d.date === resource.data?.device_date
                            ? " · 今日"
                            : ""}
                        </Table.Td>
                        <Table.Td ta="right">{formatBytes(d.bytes)}</Table.Td>
                      </Table.Tr>
                    ))}
                </Table.Tbody>
              </Table>
            </Stack>
          ) : (
            <Text size="sm" c="dimmed">
              所选范围暂无记录
            </Text>
          )}
        </Panel>
      </Stack>
    </LoadState>
  );
}
export function TrafficPage() {
  const api = usePageApi(),
    { ask, navigate, observeSnapshot } = useServices(),
    op = useOperation(),
    resource = useResource(() => api.request("/state")),
    [enabled, setEnabled] = useState(false),
    [gb, setGb] = useState(""),
    [ratio, setRatio] = useState(80),
    [disconnectOnLimit, setDisconnectOnLimit] = useState(false),
    [dailyEnabled, setDailyEnabled] = useState(false),
    [dailyGb, setDailyGb] = useState(""),
    [dailyRatio, setDailyRatio] = useState(80),
    [dailyDisconnect, setDailyDisconnect] = useState(false),
    [initial, setInitial] = useState("");
  useEffect(() => {
    if (resource.data) {
      observeSnapshot?.(resource.data);
      const limit = resource.data.traffic?.limit ?? {};
      const en = Number(limit.enable) === 1;
      const amount = Number(limit.limit_bytes) || limitBytes(limit.value);
      const v = amount ? String(Number((amount / 1073741824).toFixed(2))) : "";
      const r =
        Number.isFinite(Number(limit.ratio)) && Number(limit.ratio) > 0
          ? Number(limit.ratio)
          : 80;
      const disc = Boolean(limit.disconnect_on_limit);

      const d = limit.daily ?? {};
      const den = Boolean(d.enable);
      const damt = Number(d.limit_bytes) || 0;
      const dv = damt ? String(Number((damt / 1073741824).toFixed(2))) : "";
      const dr =
        Number.isFinite(Number(d.ratio)) && Number(d.ratio) > 0
          ? Number(d.ratio)
          : 80;
      const ddisc = Boolean(d.disconnect_on_limit);

      setEnabled(en);
      setGb(v);
      setRatio(r);
      setDisconnectOnLimit(disc);
      setDailyEnabled(den);
      setDailyGb(dv);
      setDailyRatio(dr);
      setDailyDisconnect(ddisc);
      setInitial(JSON.stringify([en, v, r, disc, den, dv, dr, ddisc]));
    }
  }, [resource.data, observeSnapshot]);
  const dirty =
    JSON.stringify([
      enabled,
      gb,
      ratio,
      disconnectOnLimit,
      dailyEnabled,
      dailyGb,
      dailyRatio,
      dailyDisconnect,
    ]) !== initial;
  useDirtyGuard(!!initial && dirty);
  const t = resource.data?.traffic,
    lim = t?.limit ?? {},
    dlim = lim.daily ?? {},
    monthUsed = t
      ? Number(t.month_rx_bytes ?? 0) + Number(t.month_tx_bytes ?? 0)
      : null,
    dayUsed = t
      ? Number(t.today_rx_bytes ?? 0) + Number(t.today_tx_bytes ?? 0)
      : null,
    monthMax = Number(lim.limit_bytes) || limitBytes(lim.value),
    monthActive = Number(lim.enable) === 1 && monthMax > 0,
    monthPct = monthActive && monthUsed !== null ? (100 * monthUsed) / monthMax : 0,
    monthAlert =
      lim.month_alert_level ??
      (!monthActive || monthUsed === null
        ? "none"
        : monthUsed >= monthMax
          ? "exceeded"
          : monthPct >= (Number(lim.ratio) || 80)
            ? "warn"
            : "none"),
    dayMax = Number(dlim.limit_bytes) || 0,
    dayActive = Boolean(dlim.enable) && dayMax > 0,
    dayPct = dayActive && dayUsed !== null ? (100 * dayUsed) / dayMax : 0,
    dayAlert =
      dlim.alert_level ??
      (!dayActive || dayUsed === null
        ? "none"
        : dayUsed >= dayMax
          ? "exceeded"
          : dayPct >= (Number(dlim.ratio) || 80)
            ? "warn"
            : "none"),
    overallAlert =
      dayAlert === "exceeded" || monthAlert === "exceeded"
        ? "exceeded"
        : dayAlert === "warn" || monthAlert === "warn"
          ? "warn"
          : "none",
    anyAutoDisconnected = Boolean(
      lim.auto_disconnected || dlim.auto_disconnected,
    );
  async function save() {
    await op
      .run(
        async () => {
          const mVal = Number(gb);
          const mWarn = Math.round(Number(ratio));
          const dVal = Number(dailyGb);
          const dWarn = Math.round(Number(dailyRatio));
          if (
            enabled &&
            (!Number.isFinite(mVal) ||
              mVal <= 0 ||
              !Number.isSafeInteger(Math.round(mVal * 1024)))
          )
            throw new Error("请输入有效的月流量限额");
          if (enabled && (!Number.isFinite(mWarn) || mWarn < 1 || mWarn > 100))
            throw new Error("月限额预警比例需在 1–100% 之间");
          if (
            dailyEnabled &&
            (!Number.isFinite(dVal) ||
              dVal <= 0 ||
              !Number.isSafeInteger(Math.round(dVal * 1024)))
          )
            throw new Error("请输入有效的日流量限额");
          if (
            dailyEnabled &&
            (!Number.isFinite(dWarn) || dWarn < 1 || dWarn > 100)
          )
            throw new Error("日限额预警比例需在 1–100% 之间");

          const summaryParts = [];
          summaryParts.push(
            dailyEnabled
              ? `日限额 ${dailyGb} GB（预警 ${dWarn}%，${dailyDisconnect ? "达量自动断网" : "仅提醒"}）`
              : "日限额：不限量",
          );
          summaryParts.push(
            enabled
              ? `月限额 ${gb} GB（预警 ${mWarn}%，${disconnectOnLimit ? "达量自动断网" : "仅提醒"}）`
              : "月限额：不限量",
          );
          if (
            !(await ask({
              title: "保存流量限额设置？",
              body: (
                <Stack gap={4}>
                  {summaryParts.map((line) => (
                    <Text key={line} size="sm">
                      {line}
                    </Text>
                  ))}
                </Stack>
              ),
            }))
          )
            return null;

          const payload = {
            ...(enabled
              ? {
                  enabled: 1,
                  type: 1,
                  value: String(Math.round(mVal * 1024)),
                  ratio: mWarn,
                  disconnect_on_limit: disconnectOnLimit,
                }
              : { enabled: 0, disconnect_on_limit: false }),
            daily_enabled: dailyEnabled,
            daily_limit_bytes: dailyEnabled
              ? Math.round(dVal * 1024) * 1048576
              : Number(dlim.limit_bytes) || 0,
            daily_ratio: dWarn,
            daily_disconnect_on_limit: dailyEnabled ? dailyDisconnect : false,
          };
          await api.control("traffic.set_limit", payload);
          const next = await api.request("/state");
          resource.setData(next);
          observeSnapshot?.(next);
          const nextLim = next.traffic?.limit ?? {};
          const nextDaily = nextLim.daily ?? {};
          const nextMonthExceeded =
            enabled &&
            (nextLim.month_alert_level === "exceeded" ||
              (nextLim.month_alert_level == null &&
                nextLim.alert_level === "exceeded"));
          const nextDayExceeded =
            dailyEnabled && nextDaily.alert_level === "exceeded";
          const willAutoDisconnect =
            (nextMonthExceeded && disconnectOnLimit) ||
            (nextDayExceeded && dailyDisconnect);
          if (willAutoDisconnect) {
            setTimeout(() => {
              void api
                .request("/state")
                .then((later) => {
                  resource.setData(later);
                  observeSnapshot?.(later);
                })
                .catch(() => {});
            }, 2200);
          }
          const wanStatus = String(next.net?.wan_status ?? "").toLowerCase();
          const wanConnected =
            wanStatus === "1" ||
            (wanStatus.includes("connected") &&
              !wanStatus.includes("disconnect"));
          return {
            verified:
              Number(nextLim.enable) === (enabled ? 1 : 0) &&
              Boolean(nextDaily.enable) === dailyEnabled,
            offerReconnect: !willAutoDisconnect && !wanConnected,
          };
        },
        {
          write: true,
          message: (res) =>
            res === null
              ? ""
              : res.verified
                ? "已保存并回读确认"
                : "修改已提交，回读尚未一致，请刷新确认",
        },
      )
      .then(async (res) => {
        if (!res?.offerReconnect) return;
        const reconnectNow = await ask({
          title: "是否打开蜂窝网络？",
          body: (
            <Text size="sm">
              已保存流量限额设置。当前配置未触发达量断网，且检测到移动数据处于断开状态，是否立即打开蜂窝网络？
            </Text>
          ),
          confirm: "打开蜂窝网络",
          cancel: "暂不打开",
        });
        if (!reconnectNow) return;
        await op.run(
          async () => {
            await api.control("cellular.set", { enabled: 1 });
            const later = await api.request("/state");
            resource.setData(later);
            observeSnapshot?.(later);
            return true;
          },
          { write: true, message: () => "已重新打开蜂窝网络" },
        );
      });
  }
  return (
    <Stack>
      <LoadState resource={resource}>
        {overallAlert === "exceeded" && (
          <Alert
            color="red"
            variant="filled"
            radius="lg"
            title={
              anyAutoDisconnected
                ? "流量已超限，已自动断开移动数据"
                : "流量已超出设定限额"
            }
          >
            <Group justify="space-between" align="center" gap="sm" wrap="wrap">
              <Stack gap={2}>
                {dayAlert === "exceeded" && (
                  <Text size="sm" c="white">
                    今日已用 {formatBytes(dayUsed)} / 日限额{" "}
                    {formatBytes(dayMax)}（{dayPct.toFixed(1)}%）。
                    {dlim.auto_disconnected
                      ? "已自动断开移动数据。"
                      : dlim.disconnect_on_limit
                        ? "已开启达量自动断网，正在断开移动数据。"
                        : "当前为仅提示模式，未自动断网。"}
                  </Text>
                )}
                {monthAlert === "exceeded" && (
                  <Text size="sm" c="white">
                    本月已用 {formatBytes(monthUsed)} / 月限额{" "}
                    {formatBytes(monthMax)}（{monthPct.toFixed(1)}%）。
                    {lim.auto_disconnected
                      ? "已自动断开移动数据。"
                      : lim.disconnect_on_limit
                        ? "已开启达量自动断网，正在断开移动数据。"
                        : "当前为仅提示模式，未自动断网。"}
                  </Text>
                )}
              </Stack>
              {anyAutoDisconnected && (
                <Button
                  size="compact-xs"
                  variant="white"
                  color="red"
                  onClick={() => navigate("cellular")}
                >
                  前往蜂窝网络
                </Button>
              )}
            </Group>
          </Alert>
        )}
        {overallAlert === "warn" && (
          <Alert
            color="orange"
            variant="light"
            radius="lg"
            title="流量已达预警阈值"
          >
            <Stack gap={2}>
              {dayAlert === "warn" && (
                <Text size="sm">
                  今日已用 {formatBytes(dayUsed)} / 日限额 {formatBytes(dayMax)}
                  （{dayPct.toFixed(1)}% · 预警线 {Number(dlim.ratio) || 80}%）。
                </Text>
              )}
              {monthAlert === "warn" && (
                <Text size="sm">
                  本月已用 {formatBytes(monthUsed)} / 月限额{" "}
                  {formatBytes(monthMax)}（{monthPct.toFixed(1)}% · 预警线{" "}
                  {Number(lim.ratio) || 80}%）。
                </Text>
              )}
            </Stack>
          </Alert>
        )}
        <Panel
          title="流量管理"
          right={
            <RefreshButton resource={resource} disabled={dirty || op.busy} />
          }
        >
          <Stack gap="md">
            <InfoGrid
              items={[
                ["今日用量", formatBytes(dayUsed)],
                ["日流量限额", dayActive ? formatBytes(dayMax) : "不限量"],
                ["本月用量", formatBytes(monthUsed)],
                ["月流量限额", monthActive ? formatBytes(monthMax) : "不限量"],
              ]}
            />
            {dayActive && dayUsed !== null && (
              <Stack gap={4}>
                <Group justify="space-between">
                  <Text size="xs" c="dimmed">
                    今日限额进度（{dlim.disconnect_on_limit ? "达量自动断网" : "仅提醒"}）
                  </Text>
                  <Text
                    size="xs"
                    fw={600}
                    c={
                      dayAlert === "exceeded"
                        ? "red"
                        : dayAlert === "warn"
                          ? "orange"
                          : "blue"
                    }
                  >
                    {dayPct.toFixed(1)}%
                  </Text>
                </Group>
                <Progress
                  value={Math.min(100, dayPct)}
                  size="md"
                  radius="xl"
                  color={
                    dayAlert === "exceeded"
                      ? "red"
                      : dayAlert === "warn"
                        ? "orange"
                        : "blue"
                  }
                />
              </Stack>
            )}
            {monthActive && monthUsed !== null && (
              <Stack gap={4}>
                <Group justify="space-between">
                  <Text size="xs" c="dimmed">
                    本月限额进度（{lim.disconnect_on_limit ? "达量自动断网" : "仅提醒"}）
                  </Text>
                  <Text
                    size="xs"
                    fw={600}
                    c={
                      monthAlert === "exceeded"
                        ? "red"
                        : monthAlert === "warn"
                          ? "orange"
                          : "blue"
                    }
                  >
                    {monthPct.toFixed(1)}%
                  </Text>
                </Group>
                <Progress
                  value={Math.min(100, monthPct)}
                  size="md"
                  radius="xl"
                  color={
                    monthAlert === "exceeded"
                      ? "red"
                      : monthAlert === "warn"
                        ? "orange"
                        : "blue"
                  }
                />
              </Stack>
            )}
            <SimpleGrid cols={{ base: 1, md: 2 }} spacing="md">
              <Box p="md" className="glass-subbox">
                <Stack gap="sm">
                  <Group justify="space-between">
                    <Text fw={650} size="sm">
                      日流量限额
                    </Text>
                    <Badge size="xs" variant="light" color={dailyEnabled ? "blue" : "gray"}>
                      {dailyEnabled ? "已启用" : "不限量"}
                    </Badge>
                  </Group>
                  <Switch
                    label="启用日流量限额"
                    description="每天 00:00 自动重新计数，可与月限额同时启用"
                    checked={dailyEnabled}
                    onChange={(e) => setDailyEnabled(e.target.checked)}
                    disabled={op.busy}
                  />
                  {dailyEnabled && (
                    <>
                      <SimpleGrid cols={{ base: 1, sm: 2 }}>
                        <TextInput
                          label="日限额 · GB"
                          inputMode="decimal"
                          placeholder="例如 10"
                          value={dailyGb}
                          onChange={(e) => setDailyGb(e.target.value)}
                          disabled={op.busy}
                        />
                        <NumberInput
                          label="预警比例 · %"
                          min={1}
                          max={100}
                          value={dailyRatio}
                          onChange={(v) => setDailyRatio(Number(v) || 80)}
                          disabled={op.busy}
                        />
                      </SimpleGrid>
                      <Switch
                        label="达量自动断网（日）"
                        description="当日用满 100% 时自动断开移动数据（每日仅触发一次）；关闭则仅提醒"
                        checked={dailyDisconnect}
                        onChange={(e) => setDailyDisconnect(e.target.checked)}
                        disabled={op.busy}
                      />
                    </>
                  )}
                </Stack>
              </Box>

              <Box p="md" className="glass-subbox">
                <Stack gap="sm">
                  <Group justify="space-between">
                    <Text fw={650} size="sm">
                      月流量限额
                    </Text>
                    <Badge size="xs" variant="light" color={enabled ? "blue" : "gray"}>
                      {enabled ? "已启用" : "不限量"}
                    </Badge>
                  </Group>
                  <Switch
                    label="启用月流量限额"
                    description="按每月结算日重新计数，关闭时显示“不限量”"
                    checked={enabled}
                    onChange={(e) => setEnabled(e.target.checked)}
                    disabled={op.busy}
                  />
                  {enabled && (
                    <>
                      <SimpleGrid cols={{ base: 1, sm: 2 }}>
                        <TextInput
                          label="月限额 · GB"
                          inputMode="decimal"
                          placeholder="例如 100"
                          value={gb}
                          onChange={(e) => setGb(e.target.value)}
                          disabled={op.busy}
                        />
                        <NumberInput
                          label="预警比例 · %"
                          min={1}
                          max={100}
                          value={ratio}
                          onChange={(v) => setRatio(Number(v) || 80)}
                          disabled={op.busy}
                        />
                      </SimpleGrid>
                      <Switch
                        label="达量自动断网（月）"
                        description="当月用满 100% 时自动断开移动数据（每周期仅触发一次）；关闭则仅提醒"
                        checked={disconnectOnLimit}
                        onChange={(e) => setDisconnectOnLimit(e.target.checked)}
                        disabled={op.busy}
                      />
                    </>
                  )}
                </Stack>
              </Box>
            </SimpleGrid>
            <Group justify="space-between">
              <Button variant="light" onClick={() => navigate("usage")}>
                历史流量统计
              </Button>
              <Button loading={op.busy} disabled={!dirty} onClick={save}>
                保存
              </Button>
            </Group>
          </Stack>
        </Panel>
      </LoadState>
    </Stack>
  );
}
export function DevicePage() {
  const api = usePageApi(),
    { ask } = useServices(),
    op = useOperation(),
    resource = useResource(
      async () => {
        const [state, opts] = await Promise.all([
          api.request("/state"),
          api.control("device.options.status").catch(() => null),
        ]);
        return { state, opts };
      },
      [],
      5000,
    ),
    s = resource.data?.state,
    opts = resource.data?.opts,
    d = s?.device ?? {},
    system = s?.system ?? {},
    b = s?.battery ?? {};
  async function reboot() {
    if (
      await ask({
        title: "重启设备？",
        body: <Text size="sm">连接会中断，请等待设备启动后重新登录。</Text>,
        confirm: "重启",
      })
    )
      await op.run(() => api.control("device.reboot"), {
        write: true,
        message: "重启请求已提交，等待设备恢复",
      });
  }
  async function poweroff() {
    if (
      await ask({
        title: "关闭设备电源？",
        body: (
          <Text size="sm">
            设备将彻底关机，需要手动按机身电源键才能重新开机。
          </Text>
        ),
        confirm: "确认关机",
      })
    )
      await op.run(() => api.control("device.poweroff"), {
        write: true,
        message: "关机请求已提交，设备正在关机",
      });
  }
  return (
    <Stack>
      <LoadState resource={resource}>
        <Panel
          title="设备信息"
          icon={Info}
          right={<RefreshButton resource={resource} />}
        >
          <InfoGrid
            items={[
              ["设备名称", d.nickname || d.alias_name],
              ["机型", d.market_name || d.model_name || system.model],
              ["硬件版本", d.hardware_version],
              ["固件版本", system.sw_version || d.sw_version],
              ["datad 版本", s?.datad?.version],
              [
                "运行时长",
                system.uptime == null
                  ? null
                  : `${Math.floor(system.uptime / 86400)} 天 ${Math.floor((system.uptime % 86400) / 3600)} 时 ${Math.floor((system.uptime % 3600) / 60)} 分`,
              ],
              [
                "CPU 温度",
                system.cpu_temp == null ? null : `${system.cpu_temp} ℃`,
              ],
              [
                "CPU 使用率",
                system.cpu_usage == null ? null : `${system.cpu_usage}%`,
              ],
              [
                "内存使用率",
                system.mem_used_pct == null ? null : `${system.mem_used_pct}%`,
              ],
              [
                "电量",
                b.percent == null || b.percent < 0 ? null : `${b.percent}%`,
              ],
              [
                "充电状态",
                { 1: "正在充电", 2: "放电中", 3: "未充电", 4: "已充满" }[
                  b.charging
                ],
              ],
              ["电池温度", b.temp == null ? null : `${b.temp} ℃`],
              [
                "电压",
                b.bat_uv == null
                  ? null
                  : `${(b.bat_uv / 1000000).toFixed(2)} V`,
              ],
              [
                "电流",
                b.bat_ua == null ? null : `${(b.bat_ua / 1000).toFixed(0)} mA`,
              ],
              ["运营商", localizedOperator(s?.net)],
              ["网络", s?.net?.type],
              ["SIM 卡槽", s?.sim?.current_slot],
              ["IMEI", s?.modem?.imei || system.imei],
              ["ICCID", s?.sim?.iccid],
              ["IMSI", s?.sim?.imsi],
              [
                "官方 FOTA 状态",
                opts?.fota_status_valid ? opts.fota_status : null,
              ],
            ]}
          />
          <Group mt="lg">
            <Button
              variant="light"
              color="red"
              loading={op.busy}
              onClick={reboot}
            >
              重启设备
            </Button>
            <Button
              variant="subtle"
              color="red"
              loading={op.busy}
              onClick={poweroff}
            >
              关闭电源
            </Button>
          </Group>
        </Panel>
      </LoadState>
    </Stack>
  );
}
