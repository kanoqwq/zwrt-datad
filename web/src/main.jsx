import React, {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import {
  ActionIcon,
  Alert,
  AppShell,
  Avatar,
  Badge,
  Box,
  Breadcrumbs,
  Burger,
  Button,
  Card,
  Center,
  Checkbox,
  Container,
  Divider,
  Drawer,
  ScrollArea,
  Group,
  Loader,
  MantineProvider,
  Modal,
  NavLink,
  PasswordInput,
  Skeleton,
  Stack,
  Text,
  TextInput,
  Title,
  Tooltip,
  UnstyledButton,
  createTheme,
  useComputedColorScheme,
  useMantineColorScheme,
} from "@mantine/core";
import { useMediaQuery } from "@mantine/hooks";
import { GithubCard } from "./github-card.jsx";
import { PageSkeleton } from "./forms.jsx";
import {
  DEFAULT_THEME_PREFS,
  ThemeBackdrop,
  ThemeStudioButton,
  ThemeStudioDrawer,
  applyThemePrefsToDom,
  clearLegacyLocalTheme,
  dataUrlToBlob,
  fetchServerTheme,
  generateBrandScale,
  readLegacyLocalTheme,
  sanitizeThemePrefs,
  toServerThemePayload,
} from "./theme-studio.jsx";
import { ToastHost } from "./toast.jsx";
import { toast } from "../toasts.js";
import {
  AnimatePresence,
  MotionConfig,
  motion,
  useReducedMotion,
} from "motion/react";
import {
  Activity,
  ArrowRight,
  BatteryCharging,
  Cable,
  Cat,
  ChartNoAxesCombined,
  Check,
  ChevronRight,
  Cpu,
  Database,
  ExternalLink,
  FileClock,
  FolderOpen,
  Globe,
  HardDrive,
  History,
  Info,
  KeyRound,
  LayoutDashboard,
  LogOut,
  Monitor,
  Moon,
  Nfc,
  Radio,
  RefreshCw,
  Repeat,
  Shield,
  ShieldAlert,
  SlidersHorizontal,
  ShieldBan,
  Sun,
  Terminal,
  Usb,
  Users,
  Wifi,
  X,
  Zap,
  Settings,
  Antenna,
  Archive,
  MessageSquare,
  Network,
} from "lucide-react";
import {
  DEFAULT_SIDEBAR_PINS,
  MAX_SIDEBAR_PINS,
  loadPinnedIds,
  movePinnedId,
  savePinnedIds,
  togglePinnedId,
} from "./sidebar-menu.js";
import { createLoginPreferences } from "../login-preferences.js";
import { Client, display, formatBytes } from "../core.js";
import { usePageApi } from "./hooks.jsx";
import { EfsClient } from "../efs.js";
import { deviceProfiles, saveDeviceProfile } from "../device-profiles.js";
import { SignalSummaryStore } from "../signal-cache.js";
import {
  CountdownButton,
  EfsStatus,
  Panel,
  Services,
  notify,
  useServices,
} from "./ui.jsx";
import "@mantine/core/styles.css";
import "@mantine/notifications/styles.css";
import "@mantine/charts/styles.css";
import "./style.css";
import { OemReminder } from "./oem-reminder.jsx";

const loadOverview = () => import("./overview.jsx");
const loadSignal = () => import("./signal-page.jsx");
const loadEfs = () => import("./efs-pages.jsx");
const loadNetwork = () => import("./network-pages.jsx");
const loadSms = () => import("./sms-page.jsx");
const loadApn = () => import("./apn-page.jsx");
const loadWifi = () => import("./wifi-page.jsx");
const loadClients = () => import("./clients-page.jsx");
const loadSettings = () => import("./settings-pages.jsx");
const loadAutomation = () => import("./automation-pages.jsx");
const loadForward = () => import("./forward-page.jsx");
const loadNms = () => import("./nms-page.jsx");
const loadDevui = () => import("./devui-page.jsx");
const loadBattery = () => import("./battery-page.jsx");
const loadPowerbank = () => import("./powerbank-page.jsx");
const loadAdblock = () => import("./adblock-page.jsx");
const loadRepeater = () => import("./repeater-page.jsx");
const loadCat = () => import("./cat-page.jsx");
const loadTtl = () => import("./ttl-page.jsx");
const loadCpu = () => import("./cpu-page.jsx");
const loadNfc = () => import("./nfc-page.jsx");
const loadModemFeatures = () => import("./modem-features-page.jsx");
const loadBackup = () => import("./backup-page.jsx");
const loadTools = () => import("./device-tools.jsx");
const pagePrefetchers = {
  overview: loadOverview,
  params: loadNetwork,
  bands: loadNetwork,
  "cell-lock": loadNetwork,
  sms: loadSms,
  apn: loadApn,
  wifi: loadWifi,
  repeater: loadRepeater,
  cat: loadCat,
  nfc: loadNfc,
  "modem-features": loadModemFeatures,
  clients: loadClients,
  signal: loadSignal,
  efs: loadEfs,
  nv: loadEfs,
  settings: loadSettings,
  cellular: loadSettings,
  lan: loadSettings,
  ttl: loadTtl,
  usage: loadSettings,
  traffic: loadSettings,
  device: loadSettings,
  cpu: loadCpu,
  tasks: loadAutomation,
  activity: loadAutomation,
  recovery: loadAutomation,
  forward: loadForward,
  nms: loadNms,
  devui: loadDevui,
  battery: loadBattery,
  powerbank: loadPowerbank,
  adblock: loadAdblock,
  shell: loadTools,
  ota: loadTools,
  backup: loadBackup,
  oem: loadTools,
  password: loadTools,
};
const prefetched = new Set();
function prefetchPage(id) {
  if (prefetched.has(id)) return;
  const loader = pagePrefetchers[id];
  if (!loader) return;
  prefetched.add(id);
  void loader().catch(() => prefetched.delete(id));
}
const OverviewPage = lazy(() =>
  loadOverview().then((m) => ({ default: m.OverviewPage })),
);
const SignalPage = lazy(() =>
  loadSignal().then((m) => ({ default: m.SignalPage })),
);
const EfsPage = lazy(() => loadEfs().then((m) => ({ default: m.EfsPage })));
const NvPage = lazy(() => loadEfs().then((m) => ({ default: m.NvPage })));
const lazyExport = (path, name) =>
  lazy(() => path().then((m) => ({ default: m[name] })));
const ParamsPage = lazyExport(loadNetwork, "ParamsPage");
const BandPage = lazyExport(loadNetwork, "BandPage");
const CellLockPage = lazyExport(loadNetwork, "CellLockPage");
const SmsPage = lazyExport(loadSms, "SmsPage");
const ApnPage = lazyExport(loadApn, "ApnPage");
const WifiPage = lazyExport(loadWifi, "WifiPage");
const ClientsPage = lazyExport(loadClients, "ClientsPage");
const settingsPages = Object.fromEntries(
  ["Settings", "Cellular", "Lan", "Usage", "Traffic", "Device"].map((name) => [
    name.toLowerCase(),
    lazyExport(loadSettings, name + "Page"),
  ]),
);
const automationPages = Object.fromEntries(
  ["Tasks", "Activity", "Recovery"].map((name) => [
    name.toLowerCase(),
    lazyExport(loadAutomation, name + "Page"),
  ]),
);
const ForwardPage = lazyExport(loadForward, "ForwardPage");
const NmsPage = lazyExport(loadNms, "NmsPage");
const DevuiPage = lazyExport(loadDevui, "DevuiPage");
const BatteryPage = lazyExport(loadBattery, "BatteryPage");
const PowerbankPage = lazyExport(loadPowerbank, "PowerbankPage");
const AdblockPage = lazyExport(loadAdblock, "AdblockPage");
const RepeaterPage = lazyExport(loadRepeater, "RepeaterPage");
const CatPage = lazyExport(loadCat, "CatPage");
const TtlPage = lazyExport(loadTtl, "TtlPage");
const CpuPage = lazyExport(loadCpu, "CpuPage");
const NfcPage = lazyExport(loadNfc, "NfcPage");
const ModemFeaturesPage = lazyExport(loadModemFeatures, "ModemFeaturesPage");
const BackupPage = lazyExport(loadBackup, "BackupPage");
const toolsPages = Object.fromEntries(
  ["Shell", "Ota", "Oem", "Password"].map((name) => [
    name.toLowerCase(),
    lazyExport(loadTools, name + "Page"),
  ]),
);
const pages = [
  {
    id: "overview",
    label: "设备概览",
    icon: LayoutDashboard,
    caption: "当前连接、无线信号与设备运行状态。",
  },
  {
    id: "params",
    label: "信号参数",
    icon: Radio,
    caption: "服务小区、邻区与全部已上报载波。",
  },
  {
    id: "bands",
    label: "频段与小区",
    icon: Antenna,
    caption: "读取网络模式与频段，设置频段和小区锁定。",
  },
  {
    id: "sms",
    label: "短信",
    icon: MessageSquare,
    caption: "查看收发记录、发送和管理短信。",
  },
  {
    id: "settings",
    label: "设置",
    icon: Settings,
    caption: "网络、设备和自动化管理。",
  },
  {
    id: "signal",
    label: "信令分析",
    icon: Activity,
    caption: "实时信令、协议树与无线解析卡片。",
  },
  {
    id: "efs",
    label: "EFS 管理器",
    icon: FolderOpen,
    caption: "安全浏览与管理基带文件系统。",
  },
  {
    id: "nv",
    label: "NV 工具",
    icon: Database,
    caption: "查询 NV 参数，生成和管理设备配置。",
  },
  ...[
    ["cell-lock", "小区锁定", Antenna],
    ["apn", "APN 管理", Network],
    ["wifi", "热点设置", Wifi],
    ["repeater", "Wi-Fi 中继", Repeat],
    ["cat", "养猫", Cat],
    ["nfc", "NFC 一碰连", Nfc],
    ["clients", "已连设备", Users],
    ["cellular", "蜂窝网络", Radio],
    ["lan", "LAN 设置", Cable],
    ["ttl", "蜂窝 TTL 与网络性能", SlidersHorizontal],
    ["adblock", "DNS 广告过滤", ShieldBan],
    ["traffic", "流量管理", ChartNoAxesCombined],
    ["usage", "历史流量统计", History],
    ["device", "设备信息", Info],
    ["cpu", "CPU 与温控管理", Cpu],
    ["forward", "短信转发", MessageSquare],
    ["tasks", "定时任务", FileClock],
    ["activity", "通知与执行记录", History],
    ["recovery", "断网自动恢复", RefreshCw],
    ["shell", "Root Shell", Terminal],
    ["ota", "datad 更新", HardDrive],
    ["backup", "配置备份与恢复", Archive],
    ["nms", "NMS 远程管理", Globe],
    ["oem", "官方后台避让", Shield],
    ["password", "修改后台密码", KeyRound],
    ["devui", "屏幕 UI (DevUI)", Monitor, "https://github.com/33333s/zwrt-devui"],
    ["modem-features", "基带特性 · U50 Pro", Radio],
    ["battery", "电池监控与曲线", BatteryCharging],
    ["powerbank", "USB-A 供电管理", Usb],
  ].map(([id, label, icon, href]) => ({
    id,
    label,
    icon: icon ?? Settings,
    caption: "设备配置与运行状态。",
    ...(href ? { href } : {}),
  })),
];
function PageContent({ page }) {
  const component = {
    overview: OverviewPage,
    params: ParamsPage,
    bands: BandPage,
    "cell-lock": CellLockPage,
    sms: SmsPage,
    apn: ApnPage,
    wifi: WifiPage,
    repeater: RepeaterPage,
    cat: CatPage,
    nfc: NfcPage,
    clients: ClientsPage,
    signal: SignalPage,
    forward: ForwardPage,
    nms: NmsPage,
    devui: DevuiPage,
    "modem-features": ModemFeaturesPage,
    battery: BatteryPage,
    powerbank: PowerbankPage,
    adblock: AdblockPage,
    ttl: TtlPage,
    cpu: CpuPage,
    backup: BackupPage,
    ...settingsPages,
    ...automationPages,
    ...toolsPages,
  }[page];
  if (component) return React.createElement(component);
  return (
    <EfsGate key={page}>{page === "efs" ? <EfsPage /> : <NvPage />}</EfsGate>
  );
}
function useDialogs() {
  const [config, setConfig] = useState(null),
    pending = useRef(null),
    navigationPending = useRef(null),
    current = useRef(config),
    reduce = useReducedMotion();
  current.current = config;
  function resumeEditing() {
    navigationPending.current?.(false);
    navigationPending.current = null;
    setConfig((c) => ({ ...c, discard: false }));
  }
  function close(value = false, force = false, discardConfirmed = false) {
    const c = current.current;
    if (!force && c?.opened) {
      if (!value && c.discard && !discardConfirmed) {
        resumeEditing();
        return;
      }
      if (!value && c.dirty?.() && !discardConfirmed) {
        setConfig((c) => ({ ...c, discard: true }));
        return;
      }
      if (value && c.validate) {
        try {
          c.validate();
        } catch (e) {
          setConfig((c) => ({ ...c, error: e.message }));
          return;
        }
      }
    }
    navigationPending.current?.(discardConfirmed && !force);
    navigationPending.current = null;
    pending.current?.(value);
    pending.current = null;
    setConfig((c) => (c ? { ...c, opened: false } : null));
  }
  async function allowNavigation() {
    const c = current.current;
    if (!c?.opened) return true;
    if (c.dirty?.()) {
      navigationPending.current?.(false);
      setConfig((c) => ({ ...c, discard: true }));
      return new Promise((resolve) => {
        navigationPending.current = resolve;
      });
    }
    close(false, true);
    return true;
  }
  function ask(options) {
    navigationPending.current?.(false);
    navigationPending.current = null;
    pending.current?.(false);
    return new Promise((resolve) => {
      pending.current = resolve;
      setConfig({ ...options, key: Date.now(), opened: true });
    });
  }
  useEffect(
    () => () => {
      pending.current?.(false);
      navigationPending.current?.(false);
    },
    [],
  );
  const modal = (
    <Modal
      zIndex={500}
      opened={!!config?.opened}
      onClose={() => close(false)}
      title={<Text fw={650}>{config?.title}</Text>}
      size={config?.wide ? "xl" : "md"}
      centered
      radius="lg"
      padding="lg"
      overlayProps={{ backgroundOpacity: 0.28, blur: config?.overlayBlur ?? 4 }}
      transitionProps={{ transition: "pop", duration: reduce ? 0 : 180 }}
      onExitTransitionEnd={() => setConfig((c) => (c?.opened ? c : null))}
    >
      {config && (
        <Stack gap="md">
          {config.subtitle && (
            <Text size="xs" c="dimmed" className="value">
              {config.subtitle}
            </Text>
          )}
          <Box style={{ display: config.discard ? "none" : undefined }}>
            {config.body}
          </Box>
          {config.error && !config.discard && (
            <Alert color="red">{config.error}</Alert>
          )}
          {config.discard && <Alert color="orange">放弃未保存的修改？</Alert>}
          <Divider />
          <Group justify="flex-end">
            {config.discard ? (
              <>
                <Button variant="default" onClick={resumeEditing}>
                  继续编辑
                </Button>
                <Button color="red" onClick={() => close(false, false, true)}>
                  放弃修改
                </Button>
              </>
            ) : (
              <>
                <Button variant="default" onClick={() => close(false)}>
                  {config.cancel ?? "取消"}
                </Button>
                {config.confirm !== null && (
                  <CountdownButton
                    key={config.key}
                    seconds={config.countdown ?? 0}
                    color={config.danger ? "red" : "blue"}
                    onClick={() => close(true)}
                  >
                    {config.confirm ?? "确认"}
                  </CountdownButton>
                )}
              </>
            )}
          </Group>
        </Stack>
      )}
    </Modal>
  );
  return { ask, modal, close, allowNavigation, visible: config !== null };
}
function Brand({ large = false }) {
  return (
    <Group gap={11} wrap="nowrap">
      <span className={large ? "brand-icon large" : "brand-icon"}>
        <Zap size={large ? 24 : 20} fill="currentColor" strokeWidth={1.4} />
      </span>
      <Box>
        <Text className="brand-name" fw={700} fz={large ? 24 : 21}>
          datad<span className="brand-period">.</span>
        </Text>
        {large && (
          <Text size="xs" c="dimmed" mt={2}>
            设备管理控制台
          </Text>
        )}
      </Box>
    </Group>
  );
}
function ThemeToggle({ compact = false, onSchemeChange }) {
  const { setColorScheme } = useMantineColorScheme();
  const computed = useComputedColorScheme("light", {
    getInitialValueInEffect: true,
  });
  const isDark = computed === "dark";
  const iconSize = compact ? 14 : 15;
  const pad = compact ? "3px 6px" : "4px 7px";
  const label = isDark
    ? "当前：夜间模式（点击切换白天）"
    : "当前：白天模式（点击切换夜间）";

  function handleToggle(e) {
    const next = isDark ? "light" : "dark";
    const reduced =
      typeof window !== "undefined" &&
      window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches;
    if (typeof document === "undefined" || !document.startViewTransition || reduced) {
      setColorScheme(next);
      onSchemeChange?.(next);
      return;
    }
    const rect = e.currentTarget.getBoundingClientRect();
    const hasPointer = e.clientX > 0 || e.clientY > 0;
    const x = hasPointer ? e.clientX : rect.left + rect.width / 2;
    const y = hasPointer ? e.clientY : rect.top + rect.height / 2;
    const endRadius = Math.hypot(
      Math.max(x, window.innerWidth - x),
      Math.max(y, window.innerHeight - y),
    );
    const transition = document.startViewTransition(() => {
      flushSync(() => setColorScheme(next));
    });
    onSchemeChange?.(next);
    transition.ready
      .then(() => {
        document.documentElement.animate(
          {
            clipPath: [
              `circle(0px at ${x}px ${y}px)`,
              `circle(${endRadius}px at ${x}px ${y}px)`,
            ],
          },
          {
            duration: 460,
            easing: "cubic-bezier(0.22, 1, 0.36, 1)",
            pseudoElement: "::view-transition-new(root)",
          },
        );
      })
      .catch(() => {});
  }

  return (
    <Tooltip label={label}>
      <UnstyledButton
        type="button"
        aria-label={label}
        aria-pressed={isDark}
        onClick={handleToggle}
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: 2,
          padding: 2,
          borderRadius: 999,
          border: isDark
            ? "1px solid rgba(148, 163, 184, 0.24)"
            : "1px solid rgba(15, 23, 42, 0.12)",
          background: isDark
            ? "rgba(255, 255, 255, 0.05)"
            : "rgba(15, 23, 42, 0.04)",
          cursor: "pointer",
          transition: "background 150ms ease, border-color 150ms ease",
        }}
      >
        <span
          style={{
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            padding: pad,
            borderRadius: 999,
            background: !isDark ? "rgba(245, 158, 11, 0.18)" : "transparent",
            color: !isDark ? "#d97706" : "rgba(148, 163, 184, 0.55)",
            transition: "all 150ms ease",
          }}
        >
          <Sun size={iconSize} strokeWidth={!isDark ? 2.2 : 1.7} />
        </span>
        <span
          style={{
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            padding: pad,
            borderRadius: 999,
            background: isDark ? "rgba(99, 102, 241, 0.26)" : "transparent",
            color: isDark ? "#a5b4fc" : "rgba(100, 116, 139, 0.55)",
            transition: "all 150ms ease",
          }}
        >
          <Moon size={iconSize} strokeWidth={isDark ? 2.2 : 1.7} />
        </span>
      </UnstyledButton>
    </Tooltip>
  );
}
function Login({ api, onConnected, themePrefs, onOpenTheme, onSchemeChange }) {
  const preferences = useMemo(() => createLoginPreferences(api.base), [api]);
  const [saved] = useState(() => preferences.read());
  const [user, setUser] = useState(saved?.user ?? "admin"),
    [password, setPassword] = useState(saved?.password ?? ""),
    [remember, setRemember] = useState(!!saved),
    [automatic, setAutomatic] = useState(saved?.auto ?? false),
    [hasSaved, setHasSaved] = useState(!!saved),
    [autoBusy, setAutoBusy] = useState(false),
    [token, setToken] = useState(""),
    [advanced, setAdvanced] = useState(false),
    [busy, setBusy] = useState(false),
    [error, setError] = useState("");
  const attempt = useRef(null),
    alive = useRef(true),
    autoAttempted = useRef(false);
  async function submit(event, service = false, auto = false) {
    event?.preventDefault();
    if (attempt.current) return;
    const controller = new AbortController();
    attempt.current = controller;
    setBusy(true);
    setAutoBusy(auto);
    setError("");
    try {
      api.reset();
      if (service) {
        api.token = token.trim();
        if (!api.token) throw new Error("请输入服务 Token");
      } else {
        await api.login(user, password, { signal: controller.signal });
        if (remember) {
          const stored = preferences.save(user, password, automatic);
          if (alive.current) setHasSaved(stored);
          if (!stored) {
            preferences.clear();
            notify("浏览器未能保存密码，本次仍可登录", true);
          }
        } else preferences.clear();
        preferences.allowAuto();
      }
      await onConnected({ signal: controller.signal });
      if (alive.current) {
        setPassword("");
        setToken("");
      }
    } catch (e) {
      if (attempt.current !== controller || !alive.current) return;
      api.reset();
      if (e.status === 401 && auto) {
        preferences.setAutomatic(false);
        setAutomatic(false);
      }
      setError(
        (auto ? "自动登录失败：" : "") +
          (e.status === 401 ? "请检查用户名和密码。" : e.message),
      );
    } finally {
      if (attempt.current === controller) {
        attempt.current = null;
        if (alive.current) {
          setBusy(false);
          setAutoBusy(false);
        }
      }
    }
  }
  function cancelAuto() {
    const running = attempt.current;
    attempt.current = null;
    running?.abort();
    api.reset();
    preferences.suppressAuto();
    setBusy(false);
    setAutoBusy(false);
    setError("");
  }
  function forgetSaved() {
    if (attempt.current) cancelAuto();
    if (!preferences.clear()) {
      notify("浏览器未能清除已保存的登录信息", true);
      return;
    }
    preferences.suppressAuto();
    setUser("admin");
    setPassword("");
    setRemember(false);
    setAutomatic(false);
    setHasSaved(false);
    setError("");
  }
  useEffect(() => {
    alive.current = true;
    if (!autoAttempted.current && preferences.canAutoLogin()) {
      autoAttempted.current = true;
      void submit(null, false, true);
    }
    return () => {
      alive.current = false;
      attempt.current?.abort();
    };
  }, []);
  return (
    <div className="login-shell">
      <div className="login-story">
        <Brand large />
        <div className="login-art">
          <div className="orbit orbit-one" />
          <div className="orbit orbit-two" />
          <div className="orbit orbit-three" />
          <div className="radio-orb">
            <Radio size={48} strokeWidth={1} />
          </div>
          <span className="orbit-dot dot-one" />
          <span className="orbit-dot dot-two" />
        </div>
        <Box>
          <Badge variant="outline" color="blue" mb="lg">
            datad 网页版
          </Badge>
          <Title order={1} fw={550} fz={34} lh={1.5}>
            高级管理控制台
          </Title>
          <Text size="sm" mt="lg" className="story-caption">
            面向中兴 ARM64 5G 路由设备的统一数据与控制服务。
          </Text>
        </Box>
        <Text size="xs" className="story-footer">
          适用于支持 datad 的设备
        </Text>
      </div>
      <Center className="login-form-area" p="lg">
        <motion.div
          initial={{ opacity: 0, y: 10 }}
          animate={{ opacity: 1, y: 0 }}
          transformTemplate={({ y }, generated) =>
            !y || y === 0 || y === "0px" ? "none" : generated
          }
          transition={{ duration: 0.28, ease: [0.22, 1, 0.36, 1] }}
          className="login-container"
        >
          <Stack gap={28}>
            <Group justify="space-between">
              <Box hiddenFrom="md">
                <Brand />
              </Box>
              <Text size="xs" c="dimmed" visibleFrom="md">
                欢迎使用 datad
              </Text>
              <Group gap={8} wrap="nowrap">
                <ThemeStudioButton
                  prefs={themePrefs}
                  online
                  onClick={onOpenTheme}
                />
                <ThemeToggle onSchemeChange={onSchemeChange} />
              </Group>
            </Group>
            <Box>
              <Title order={2} fw={600} fz={27}>
                高级管理控制台
              </Title>
              <Text c="dimmed" size="sm" mt={9}>
                输入设备的管理账号和密码。
              </Text>
            </Box>
            <form onSubmit={submit}>
              <Stack gap="lg">
                <TextInput
                  label="用户名"
                  value={user}
                  onChange={(e) => setUser(e.target.value)}
                  autoComplete="username"
                  disabled={busy}
                  required
                  maxLength={128}
                  size="md"
                />
                <PasswordInput
                  label="管理密码"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  autoComplete="current-password"
                  disabled={busy}
                  required
                  maxLength={512}
                  size="md"
                />
                <Stack gap={9}>
                  <Group justify="space-between">
                    <Checkbox
                      label="记住密码"
                      checked={remember}
                      disabled={busy}
                      onChange={(e) => {
                        const checked = e.currentTarget.checked;
                        if (!checked && !preferences.clear()) {
                          notify("浏览器未能清除保存的密码", true);
                          return;
                        }
                        setRemember(checked);
                        if (!checked) {
                          setHasSaved(false);
                          setAutomatic(false);
                        }
                      }}
                    />
                    <Checkbox
                      label="自动登录"
                      checked={automatic}
                      disabled={busy}
                      onChange={(e) => {
                        const checked = e.currentTarget.checked;
                        if (hasSaved && !preferences.setAutomatic(checked)) {
                          notify("浏览器未能保存登录选项", true);
                          return;
                        }
                        setAutomatic(checked);
                        if (checked) setRemember(true);
                      }}
                    />
                  </Group>
                  <Group justify="space-between" gap={6}>
                    <Text fz={11} c="dimmed">
                      仅保存在当前浏览器
                    </Text>
                    {hasSaved && (
                      <Button
                        variant="subtle"
                        size="compact-xs"
                        onClick={forgetSaved}
                        disabled={busy}
                      >
                        清除登录信息
                      </Button>
                    )}
                  </Group>
                </Stack>
                {error && (
                  <Alert color="red" role="alert">
                    {error}
                  </Alert>
                )}
                <Button
                  type="submit"
                  loading={busy}
                  fullWidth
                  size="md"
                  mt={5}
                  rightSection={<ArrowRight size={16} />}
                >
                  {autoBusy ? "正在自动登录" : "登录设备"}
                </Button>
                {autoBusy && (
                  <Button variant="default" onClick={cancelAuto}>
                    取消自动登录
                  </Button>
                )}
              </Stack>
            </form>
            <Box>
              <UnstyledButton
                disabled={busy}
                onClick={() => setAdvanced(!advanced)}
              >
                <Group gap={5}>
                  <Text size="xs" c="dimmed">
                    {advanced ? "收起服务 Token 登录" : "使用服务 Token 登录"}
                  </Text>
                  <ChevronRight
                    size={12}
                    style={{
                      color: "var(--subtle)",
                      transform: advanced ? "rotate(90deg)" : "rotate(0deg)",
                      transition: "transform 220ms cubic-bezier(0.22, 1, 0.36, 1)",
                    }}
                  />
                </Group>
              </UnstyledButton>
              <AnimatePresence initial={false}>
                {advanced && (
                  <motion.div
                    key="token-panel"
                    initial={{ height: 0, opacity: 0 }}
                    animate={{ height: "auto", opacity: 1 }}
                    exit={{ height: 0, opacity: 0 }}
                    transition={{ duration: 0.24, ease: [0.22, 1, 0.36, 1] }}
                    className="panel-body"
                  >
                    <Stack gap="sm" pt={12}>
                      <PasswordInput
                        label="服务 Token"
                        autoComplete="off"
                        value={token}
                        onChange={(e) => setToken(e.target.value)}
                      />
                      <Button
                        variant="light"
                        loading={busy}
                        onClick={() => void submit(null, true)}
                      >
                        连接
                      </Button>
                    </Stack>
                  </motion.div>
                )}
              </AnimatePresence>
            </Box>
            <GithubCard />
          </Stack>
        </motion.div>
      </Center>
    </div>
  );
}
const APP_SHELL_HEADER = { height: 65 };
const APP_SHELL_NAVBAR = {
  width: 236,
  breakpoint: "sm",
  collapsed: { mobile: true },
};
function WorkspaceStage({ reducedMotion, children }) {
  const [animating, setAnimating] = useState(!reducedMotion);
  return (
    <motion.div
      className="workspace-stage"
      data-ws-anim={animating ? "1" : undefined}
      initial={reducedMotion ? false : { "--ws-o": 0 }}
      animate={{
        "--ws-o": 1,
        transition: {
          duration: reducedMotion ? 0 : 0.22,
          ease: [0.22, 1, 0.36, 1],
        },
      }}
      onAnimationComplete={(def) => {
        if (def && typeof def === "object" && def["--ws-o"] === 1) {
          setAnimating(false);
        }
      }}
    >
      {children}
    </motion.div>
  );
}
function PageStage({ reducedMotion, children }) {
  const ref = useRef(null);
  const [animating, setAnimating] = useState(!reducedMotion);
  return (
    <motion.div
      ref={ref}
      className="page-stage"
      data-stage-anim={animating ? "1" : undefined}
      initial={reducedMotion ? false : { "--stage-o": 0, "--stage-y": 10 }}
      animate={{
        "--stage-o": 1,
        "--stage-y": 0,
        transition: {
          duration: reducedMotion ? 0 : 0.28,
          ease: [0.22, 1, 0.36, 1],
        },
      }}
      exit={
        reducedMotion
          ? undefined
          : {
              "--stage-o": 0,
              "--stage-y": -4,
              transition: {
                duration: 0.1,
                ease: [0.4, 0, 1, 1],
              },
            }
      }
      onAnimationStart={() => {
        if (!reducedMotion && ref.current) ref.current.dataset.stageAnim = "1";
      }}
      onAnimationComplete={(def) => {
        if (def && typeof def === "object" && def["--stage-o"] === 1) {
          setAnimating(false);
        }
      }}
    >
      {children}
    </motion.div>
  );
}
function App({ themePrefs, onOpenTheme, onSchemeChange, onAuthApi }) {
  const [connection, setConnection] = useState(null),
    [page, setPage] = useState(
      pages.find((x) => x.id === location.hash.slice(1))?.id ?? "overview",
    ),
    [mobile, setMobile] = useState(false),
    [dangerAccepted, setDangerAccepted] = useState(false),
    [refreshTick, setRefreshTick] = useState(0),
    [online, setOnline] = useState(true),
    [networkTarget, setNetworkTarget] = useState(null),
    [trafficAlert, setTrafficAlert] = useState(null),
    [dismissedAlertLevel, setDismissedAlertLevel] = useState(null),
    [pinnedNav, setPinnedNav] = useState(() => loadPinnedIds());
  const pinnedNavRef = useRef(pinnedNav);
  pinnedNavRef.current = pinnedNav;
  const togglePinnedNav = useCallback((id) => {
    const res = togglePinnedId(pinnedNavRef.current, id);
    if (res.changed) {
      pinnedNavRef.current = res.next;
      savePinnedIds(res.next);
      setPinnedNav(res.next);
    }
    return res;
  }, []);
  const movePinnedNav = useCallback((fromIndex, toIndex) => {
    const next = movePinnedId(pinnedNavRef.current, fromIndex, toIndex);
    pinnedNavRef.current = next;
    savePinnedIds(next);
    setPinnedNav(next);
  }, []);
  const reorderPinnedNav = useCallback((orderedVisibleIds) => {
    const current = pinnedNavRef.current;
    const visibleSet = new Set(orderedVisibleIds);
    const hidden = current.filter((id) => !visibleSet.has(id));
    const next = savePinnedIds([...orderedVisibleIds, ...hidden]);
    pinnedNavRef.current = next;
    setPinnedNav(next);
  }, []);
  const resetPinnedNav = useCallback(() => {
    const next = savePinnedIds([...DEFAULT_SIDEBAR_PINS]);
    pinnedNavRef.current = next;
    setPinnedNav(next);
  }, []);
  const desktop = useMediaQuery("(min-width: 48em)"),
    reducedMotion = useReducedMotion();
  useEffect(() => {
    if (desktop) setMobile(false);
  }, [desktop]);
  const {
      ask,
      modal,
      close,
      allowNavigation,
      visible: dialogVisible,
    } = useDialogs(),
    services = useRef();
  if (!services.current) {
    const api = new Client(new URL("./", location.href), () =>
      logout("会话已过期，请重新登录"),
    );
    services.current = { api, efs: new EfsClient(api) };
  }
  const { api, efs } = services.current;
  useEffect(() => {
    onAuthApi?.(connection ? api : null);
  }, [connection, api, onAuthApi]);
  const signalCache = (services.current.signalCache ??= new SignalSummaryStore(
    api.base.href,
  ));
  const updateTrafficAlert = useCallback((snapshot) => {
    const lim = snapshot?.traffic?.limit;
    const level = lim?.alert_level;
    if (level === "warn" || level === "exceeded") {
      const scope = lim?.alert_scope || "month";
      const d = lim?.daily ?? {};
      const useDay = scope === "day";
      setTrafficAlert({
        level,
        scope,
        used: Number(useDay ? d.used_bytes : lim.used_bytes) || 0,
        limit: Number(useDay ? d.limit_bytes : lim.limit_bytes) || 0,
        percent: Number(useDay ? d.percent : lim.percent) || 0,
        dayUsed: Number(d.used_bytes) || 0,
        dayLimit: Number(d.limit_bytes) || 0,
        disconnect:
          scope === "day"
            ? Boolean(d.disconnect_on_limit)
            : scope === "both"
              ? Boolean(d.disconnect_on_limit || lim.disconnect_on_limit)
              : Boolean(lim.disconnect_on_limit),
        autoDisconnected:
          scope === "day"
            ? Boolean(d.auto_disconnected)
            : scope === "both"
              ? Boolean(d.auto_disconnected || lim.auto_disconnected)
              : Boolean(lim.auto_disconnected),
      });
    } else {
      setTrafficAlert(null);
      setDismissedAlertLevel(null);
    }
  }, []);
  const observeSnapshot = useCallback(
    (snapshot) => {
      signalCache.observe(snapshot);
      updateTrafficAlert(snapshot);
    },
    [signalCache, updateTrafficAlert],
  );
  const guards = useRef(new Set()),
    pageRef = useRef(page),
    bypass = useRef(null),
    navigationRevision = useRef(0);
  pageRef.current = page;
  useEffect(() => {
    window.scrollTo({ top: 0, left: 0, behavior: "instant" });
  }, [page]);
  const registerLeaveGuard = useCallback((check) => {
    guards.current.add(check);
    return () => guards.current.delete(check);
  }, []);
  async function canLeave() {
    if (!(await allowNavigation())) return false;
    return (
      ![...guards.current].some((check) => check()) ||
      (await ask({
        title: "放弃未保存的修改？",
        body: <Text size="sm">页面中的修改尚未提交。</Text>,
        confirm: "放弃修改",
      }))
    );
  }

  function logout(message) {
    createLoginPreferences(api.base).suppressAuto();
    setMobile(false);
    toast.clear();
    close(false, true);
    api.reset();
    signalCache.detach();
    guards.current.clear();
    setConnection(null);
    setDangerAccepted(false);
    setNetworkTarget(null);
    setTrafficAlert(null);
    setDismissedAlertLevel(null);
    if (message) notify(message, true);
  }
  async function connected(options = {}) {
    const [snapshot, capabilities] = await Promise.all([
      api.request("/state", options),
      api.request("/capabilities", options),
    ]);
    signalCache.attach(snapshot);
    updateTrafficAlert(snapshot);
    const url = new URL("ui/", api.base).href,
      displayName = deviceProfiles().find((p) => p.url === url)?.name || "";
    saveDeviceProfile(
      url,
      displayName ||
        snapshot.device?.market_name ||
        snapshot.device?.model_name ||
        "datad",
    );
    setConnection({ snapshot, capabilities, displayName });
    setOnline(true);
  }
  async function navigate(id) {
    if (id === pageRef.current) {
      setMobile(false);
      return;
    }
    if (!pages.some((x) => x.id === id)) return;
    const ticket = ++navigationRevision.current;
    const allowed = await canLeave();
    if (ticket !== navigationRevision.current || !allowed) return;
    if (["efs", "nv"].includes(pageRef.current) && !["efs", "nv"].includes(id))
      setDangerAccepted(false);
    bypass.current = id;
    location.hash = id;
    setPage(id);
    setMobile(false);
    close(false, true);
  }
  useEffect(() => {
    const update = async () => {
      const id = pages.some((x) => x.id === location.hash.slice(1))
        ? location.hash.slice(1)
        : "overview";
      if (bypass.current === id) {
        bypass.current = null;
        return;
      }
      const ticket = ++navigationRevision.current;
      if (id !== pageRef.current) {
        const allowed = await canLeave();
        if (ticket !== navigationRevision.current) return;
        if (!allowed) {
          history.replaceState(null, "", "#" + pageRef.current);
          return;
        }
      }
      if (
        ["efs", "nv"].includes(pageRef.current) &&
        !["efs", "nv"].includes(id)
      )
        setDangerAccepted(false);
      setPage(id);
    };
    addEventListener("hashchange", update);
    const exit = () => api.reset(),
      restore = (e) => {
        if (e.persisted) logout();
      };
    addEventListener("pagehide", exit);
    addEventListener("pageshow", restore);
    return () => {
      removeEventListener("hashchange", update);
      removeEventListener("pagehide", exit);
      removeEventListener("pageshow", restore);
    };
  }, []);
  const item = pages.find((x) => x.id === page),
    model =
      connection?.displayName ||
      connection?.snapshot.device?.market_name ||
      connection?.snapshot.device?.model_name ||
      "已连接设备";
  const context = {
    api,
    efs,
    ask,
    dialogVisible,
    notify,
    connection,
    logout,
    renameConnection: (name) =>
      setConnection((c) => ({ ...c, displayName: name })),
    dangerAccepted,
    acceptDanger: () => setDangerAccepted(true),
    navigate,
    refreshTick,
    setOnline,
    registerLeaveGuard,
    networkTarget,
    setNetworkTarget,
    signalCache,
    observeSnapshot,
    pinnedNav,
    maxPinnedNav: MAX_SIDEBAR_PINS,
    togglePinnedNav,
    movePinnedNav,
    reorderPinnedNav,
    resetPinnedNav,
  };
  const controls = connection?.capabilities?.controls ?? [];
  const hasDevui = controls.includes("devui.status");
  const hasPowerbank = controls.includes("powerbank.status");
  const hasNfc =
    controls.includes("device.options.status") && controls.includes("nfc.set");
  const pageById = useMemo(
    () => Object.fromEntries(pages.map((p) => [p.id, p])),
    [],
  );
  const primaryNavItems = ["overview", "params", "bands", "sms"]
    .map((id) => pageById[id])
    .filter(Boolean);
  const pinnedNavItems = pinnedNav
    .filter(
      (id) =>
        (id !== "devui" || hasDevui) &&
        (id !== "modem-features" || hasDevui) &&
        (id !== "powerbank" || hasPowerbank) &&
        (id !== "nfc" || hasNfc),
    )
    .map((id) => pageById[id])
    .filter(Boolean);
  const settingsNavItem = pageById.settings;
  const renderNavLink = ({ id, label, icon: Icon }) => (
    <NavLink
      key={id}
      component="button"
      label={label}
      active={page === id}
      onClick={() => navigate(id)}
      onMouseEnter={() => prefetchPage(id)}
      onFocus={() => prefetchPage(id)}
      leftSection={<Icon size={18} strokeWidth={1.7} />}
      rightSection={page === id ? <ChevronRight size={13} /> : null}
      variant="light"
      className="nav-link"
    />
  );
  const navigationContent = (
    <Stack className="navigation-content" h="100%" gap={20}>
      <ScrollArea className="navigation-links" type="auto" offsetScrollbars>
        <Stack gap={7}>
          <Text className="nav-caption" size="10px" lts={1.5} px={12} mb={6}>
            工作空间
          </Text>
          {primaryNavItems.map(renderNavLink)}
          {pinnedNavItems.length > 0 && (
            <>
              <Divider my={4} className="sidebar-nav-divider" />
              {pinnedNavItems.map(renderNavLink)}
            </>
          )}
          <Divider my={4} className="sidebar-nav-divider" />
          {settingsNavItem && renderNavLink(settingsNavItem)}
        </Stack>
      </ScrollArea>
      <Box mt="auto">
        <div className="sidebar-device">
          <Group gap={10} wrap="nowrap">
            <div className="device-glyph">
              <Radio size={18} />
            </div>
            <Box miw={0}>
              <Text size="sm" fw={500} className="value">
                {model}
              </Text>
              <Group gap={5} mt={5}>
                <span className={"status-dot " + (!online ? "offline" : "")} />
                <Text fz={11} className="sidebar-muted">
                  {online ? "设备已连接" : "连接中断"}
                </Text>
              </Group>
            </Box>
          </Group>
        </div>
        <GithubCard compact />
        <Group
          justify="space-between"
          className="sidebar-footer"
          mt={17}
          px={5}
        >
          <Text fz={10}>
            datad {display(connection?.snapshot.datad?.version)}
          </Text>
          <Text fz={10}>本地管理</Text>
        </Group>
      </Box>
    </Stack>
  );
  return (
    <Services.Provider value={context}>
      {!connection ? (
        <Login
          api={api}
          onConnected={connected}
          themePrefs={themePrefs}
          onOpenTheme={onOpenTheme}
          onSchemeChange={onSchemeChange}
        />
      ) : (
        <WorkspaceStage key="workspace-view" reducedMotion={reducedMotion}>
          <AppShell
            layout="alt"
            header={APP_SHELL_HEADER}
            navbar={APP_SHELL_NAVBAR}
            padding={0}
            transitionDuration={180}
            className="app-shell"
          >
          <AppShell.Navbar className="app-sidebar" p={20} visibleFrom="sm">
            <Stack h="100%" gap={28}>
              <Box className="sidebar-brand" pt={8} px={8}>
                <Brand />
              </Box>
              <Box style={{ flex: 1, minHeight: 0 }}>{navigationContent}</Box>
            </Stack>
          </AppShell.Navbar>
          <Drawer
            opened={mobile && !desktop}
            onClose={() => setMobile(false)}
            title={
              <Box className="sidebar-brand">
                <Brand />
              </Box>
            }
            position="left"
            size="min(320px, calc(100vw - 48px))"
            closeButtonProps={{ "aria-label": "关闭导航" }}
            overlayProps={{ backgroundOpacity: 0.4, blur: 2 }}
            transitionProps={{ duration: reducedMotion ? 0 : 180 }}
            classNames={{
              content: "app-sidebar mobile-navigation",
              header: "mobile-nav-header",
              body: "mobile-nav-body",
              close: "mobile-nav-close",
            }}
          >
            {navigationContent}
          </Drawer>
          <AppShell.Header px={{ base: "md", md: 32 }} className="app-header">
            <Group justify="space-between" h="100%" wrap="nowrap">
              <Group gap="sm" wrap="nowrap" className="app-header-title-group">
                <Burger
                  opened={mobile}
                  onClick={() => setMobile(!mobile)}
                  hiddenFrom="sm"
                  size="sm"
                  aria-label="打开导航"
                  aria-expanded={mobile}
                />
                <Breadcrumbs
                  className="app-header-breadcrumbs"
                  separator={<ChevronRight size={12} />}
                  separatorMargin={10}
                >
                  {desktop && <Text size="xs" c="dimmed">
                    工作空间
                  </Text>}
                  <Text size="xs" fw={500} className="app-header-current-title" title={item.label}>
                    {item.label}
                  </Text>
                </Breadcrumbs>
              </Group>
              <Group gap={10} wrap="nowrap" className="app-header-actions">
                <ThemeStudioButton
                  prefs={themePrefs}
                  online={online}
                  onClick={onOpenTheme}
                />
                <div className="header-divider" />
                <ThemeToggle compact onSchemeChange={onSchemeChange} />
                <Tooltip label="退出登录">
                  <ActionIcon
                    variant="subtle"
                    color="gray"
                    aria-label="退出登录"
                    onClick={() => logout()}
                  >
                    <LogOut size={17} />
                  </ActionIcon>
                </Tooltip>
              </Group>
            </Group>
          </AppShell.Header>
          <AppShell.Main>
            <Container size={1450} className="main-container">
              {trafficAlert &&
                page !== "traffic" &&
                !(
                  dismissedAlertLevel === trafficAlert.level ||
                  (dismissedAlertLevel === "exceeded" &&
                    trafficAlert.level === "warn")
                ) && (
                  <div
                    role="alert"
                    className={
                      "traffic-alert-banner " +
                      (trafficAlert.level === "exceeded"
                        ? "is-exceeded"
                        : "is-warn")
                    }
                  >
                    <Group
                      gap="sm"
                      wrap="nowrap"
                      align="center"
                      style={{ flex: 1, minWidth: 0 }}
                    >
                      <ShieldAlert size={19} style={{ flexShrink: 0 }} />
                      <Box style={{ minWidth: 0 }}>
                        <Text size="sm" fw={650} lh={1.35}>
                          {(() => {
                            const subject =
                              trafficAlert.scope === "day"
                                ? "今日流量"
                                : trafficAlert.scope === "both"
                                  ? "今日与本月流量"
                                  : "本月流量";
                            if (trafficAlert.level === "exceeded") {
                              return trafficAlert.autoDisconnected
                                ? `${subject}已达限额，已自动断开移动数据`
                                : `${subject}已超出设定限额`;
                            }
                            return `${subject}已达预警线（${trafficAlert.percent.toFixed(1)}%）`;
                          })()}
                        </Text>
                        <Text size="xs" className="traffic-alert-sub" mt={2}>
                          {trafficAlert.scope === "both"
                            ? `今日 ${formatBytes(trafficAlert.dayUsed)} / ${formatBytes(trafficAlert.dayLimit)} · 本月 ${formatBytes(trafficAlert.used)} / ${formatBytes(trafficAlert.limit)}。`
                            : `${trafficAlert.scope === "day" ? "今日" : "本月"}已用 ${formatBytes(trafficAlert.used)} / 限额 ${formatBytes(trafficAlert.limit)}（${trafficAlert.percent.toFixed(1)}%）。`}
                          {trafficAlert.level === "exceeded"
                            ? trafficAlert.autoDisconnected
                              ? "可调高限额或前往蜂窝网络重新拨号。"
                              : trafficAlert.disconnect
                                ? "已开启达量自动断网，正在断开移动数据。"
                                : "当前为仅提醒模式，未自动断网。"
                            : trafficAlert.disconnect
                              ? "已启用达量自动断网，满 100% 将自动断开移动数据。"
                              : "当前为仅提醒模式。"}
                        </Text>
                      </Box>
                    </Group>
                    <Group gap="xs" wrap="nowrap" className="traffic-alert-actions">
                      <Button
                        size="compact-sm"
                        radius="md"
                        variant={
                          trafficAlert.level === "exceeded"
                            ? "white"
                            : "light"
                        }
                        color={
                          trafficAlert.level === "exceeded" ? "red" : "orange"
                        }
                        onClick={() => navigate("traffic")}
                      >
                        查看流量管理
                      </Button>
                      <ActionIcon
                        size="sm"
                        radius="md"
                        variant="subtle"
                        color={
                          trafficAlert.level === "exceeded" ? "white" : "orange"
                        }
                        aria-label="关闭流量提醒"
                        onClick={() =>
                          setDismissedAlertLevel(trafficAlert.level)
                        }
                      >
                        <X size={15} />
                      </ActionIcon>
                    </Group>
                  </div>
                )}
              <AnimatePresence mode="wait">
                <PageStage key={page} reducedMotion={reducedMotion}>
                  <Group justify="space-between" align="center" mb={25} gap="sm">
                    <Box>
                      <Title
                        order={1}
                        fz={{ base: 25, sm: 27 }}
                        fw={650}
                        className="page-title"
                      >
                        {item.href ? (
                          <a
                            href={item.href}
                            target="_blank"
                            rel="noopener noreferrer"
                            className="page-title-link"
                            title={`${item.label} · GitHub（新标签页打开）`}
                            aria-label={`${item.label} GitHub 仓库（新标签页打开）`}
                          >
                            <span>{item.label}</span>
                            <ExternalLink
                              size={19}
                              className="page-title-link-icon"
                              aria-hidden="true"
                            />
                          </a>
                        ) : (
                          item.label
                        )}
                      </Title>
                      <Text size="sm" c="dimmed" mt={7} className="page-caption">
                        {item.caption}
                      </Text>
                    </Box>
                    {page === "overview" && (
                      <Button
                        variant="default"
                        size="xs"
                        leftSection={<RefreshCw size={13} />}
                        onClick={() => setRefreshTick((n) => n + 1)}
                      >
                        刷新状态
                      </Button>
                    )}
                  </Group>
                  <Suspense fallback={<PageSkeleton />}>
                    <PageContent page={page} />
                  </Suspense>
                </PageStage>
              </AnimatePresence>
              <Group
                justify="space-between"
                className="workspace-footer"
                mt={25}
              >
                <Text size="10px" c="dimmed">
                  ZWRT DATAD
                </Text>
                <Text size="10px" c="dimmed">
                  {model} · 设备管理控制台
                </Text>
              </Group>
            </Container>
          </AppShell.Main>
        </AppShell>
        </WorkspaceStage>
      )}
      {connection && <OemReminder key={api.generation} />}
      {modal}
    </Services.Provider>
  );
}
function EfsGate({ children }) {
  const {
      dangerAccepted,
      acceptDanger,
      efs: rootEfs,
      navigate,
    } = useServices(),
    pageApi = usePageApi(),
    efs = useMemo(() => rootEfs.scoped(pageApi), [rootEfs, pageApi]),
    [status, setStatus] = useState(null),
    [error, setError] = useState(""),
    [attempt, setAttempt] = useState(0),
    [riskOpen, setRiskOpen] = useState(true),
    accepted = useRef(false),
    reduce = useReducedMotion();
  useEffect(() => {
    if (!dangerAccepted) return;
    let active = true;
    efs
      .exclusive(() => efs.request("status", null))
      .then((data) => {
        if (active) {
          if (!data.available) throw new Error("后端未包含 EFS worker");
          setStatus(data);
        }
      })
      .catch((e) => {
        if (active) setError(e.message);
      });
    return () => {
      active = false;
    };
  }, [dangerAccepted, attempt]);
  function finishRisk(yes) {
    accepted.current = yes;
    setRiskOpen(false);
  }
  if (!dangerAccepted)
    return (
      <>
        <Panel title="EFS / NV" icon={ShieldAlert}>
          <Text size="sm" c="dimmed">
            确认操作风险后，连接基带文件服务。
          </Text>
        </Panel>
        <Modal
          opened={riskOpen}
          onClose={() => finishRisk(false)}
          onExitTransitionEnd={() =>
            accepted.current ? acceptDanger() : navigate("overview")
          }
          title={<Text fw={650}>EFS 操作风险提示</Text>}
          centered
          radius="lg"
          padding="xl"
          overlayProps={{ backgroundOpacity: 0.4, blur: 5 }}
          transitionProps={{ transition: "pop", duration: reduce ? 0 : 180 }}
        >
          <Stack gap="lg">
            <Center>
              <span className="risk-icon">
                <ShieldAlert size={27} strokeWidth={1.5} />
              </span>
            </Center>
            <Text size="sm" lh={1.9}>
              EFS
              包含基带关键配置。错误修改可能导致网络异常、数据丢失，甚至会损坏设备。
            </Text>
            <Alert color="orange" variant="light" radius="md">
              <Text size="xs">
                根目录及直属条目只读。删除目录仅支持空目录，不提供递归删除。
              </Text>
            </Alert>
            <Group justify="flex-end">
              <Button variant="default" onClick={() => finishRisk(false)}>
                取消
              </Button>
              <CountdownButton
                seconds={5}
                color="red"
                onClick={() => finishRisk(true)}
              >
                我已了解
              </CountdownButton>
            </Group>
          </Stack>
        </Modal>
      </>
    );
  if (error)
    return (
      <Alert color="red" title="EFS 服务不可用">
        <Stack>
          <Text size="sm">{error}</Text>
          <Button
            variant="light"
            onClick={() => {
              setError("");
              setAttempt((n) => n + 1);
            }}
          >
            重试
          </Button>
        </Stack>
      </Alert>
    );
  if (!status)
    return (
      <Center py={70}>
        <Group>
          <Loader size="sm" />
          <Text c="dimmed" size="sm">
            正在连接 EFS 服务
          </Text>
        </Group>
      </Center>
    );
  return <EfsStatus.Provider value={status}>{children}</EfsStatus.Provider>;
}
function ModalScrollArea(props) {
  return (
    <ScrollArea.Autosize
      {...props}
      type="auto"
      scrollbars="y"
      scrollbarSize={5}
      classNames={{ content: "dialog-scroll-content" }}
    />
  );
}
const BASE_DARK_SCALE = [
  "#dce4ef",
  "#b6c2d3",
  "#929fb3",
  "#75869d",
  "#435168",
  "#344157",
  "#273346",
  "#202a39",
  "#192230",
  "#111821",
];

function buildMantineTheme(prefs) {
  return createTheme({
    primaryColor: "brand",
    primaryShade: 6,
    colors: {
      dark: BASE_DARK_SCALE,
      brand: generateBrandScale(prefs.accent),
    },
    defaultRadius: prefs.radius || "md",
    fontFamily:
      '"Segoe UI", "Microsoft YaHei", "PingFang SC", "Noto Sans CJK SC", Arial, sans-serif',
    fontSizes: { xs: "11px", sm: "13px", md: "14px", lg: "16px", xl: "19px" },
    radius: { xs: "5px", sm: "7px", md: "10px", lg: "15px", xl: "22px" },
    headings: {
      fontFamily:
        '"Segoe UI", "Microsoft YaHei", "PingFang SC", Arial, sans-serif',
      fontWeight: "600",
    },
    components: {
      Button: Button.extend({ defaultProps: { fw: 500 } }),
      Card: Card.extend({ defaultProps: { radius: "lg" } }),
      Modal: Modal.extend({
        defaultProps: {
          padding: "lg",
          scrollAreaComponent: ModalScrollArea,
          lockScroll: false,
          overlayProps: { backgroundOpacity: 0.28, blur: 4 },
        },
      }),
      Drawer: Drawer.extend({
        defaultProps: { lockScroll: false },
      }),
    },
  });
}

function createMemoryColorSchemeManager() {
  let current = "auto";
  return {
    get: (defaultValue) => current || defaultValue || "auto",
    set: (value) => {
      current = value;
    },
    subscribe: () => {},
    unsubscribe: () => {},
    clear: () => {
      current = "auto";
    },
  };
}

const MEMORY_COLOR_SCHEME_MANAGER = createMemoryColorSchemeManager();

function ThemedShell({ prefs, setPrefs }) {
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [authApi, setAuthApi] = useState(null);
  const { colorScheme, setColorScheme } = useMantineColorScheme();
  const computed = useComputedColorScheme("light", {
    getInitialValueInEffect: true,
  });
  const isDark = computed === "dark";
  const saveTimerRef = useRef(0);
  const pendingMigrationRef = useRef(null);
  const migratingRef = useRef(false);
  const authApiRef = useRef(authApi);
  authApiRef.current = authApi;
  const prefsRef = useRef(prefs);
  prefsRef.current = prefs;
  const colorSchemeRef = useRef(colorScheme);
  colorSchemeRef.current = colorScheme;
  const setColorSchemeRef = useRef(setColorScheme);
  setColorSchemeRef.current = setColorScheme;

  const applyServerColorScheme = useCallback((nextScheme) => {
    const target = nextScheme || "auto";
    if (colorSchemeRef.current !== target) {
      setColorSchemeRef.current(target);
    }
  }, []);

  const runPendingMigration = useCallback(
    async (api) => {
      const legacy = pendingMigrationRef.current;
      if (!api || !legacy || migratingRef.current) return;
      migratingRef.current = true;
      pendingMigrationRef.current = null;
      try {
        if (legacy.bgMode === "upload" && legacy.bgDataUrl?.startsWith("data:image/")) {
          const blob = dataUrlToBlob(legacy.bgDataUrl);
          await api.request("/ui-theme/wallpaper", {
            method: "POST",
            body: blob,
            headers: { "Content-Type": blob.type || "image/jpeg" },
          });
        }
        const saved = await api.request("/ui-theme", {
          method: "POST",
          body: toServerThemePayload(legacy),
        });
        clearLegacyLocalTheme();
        if (saved) {
          const clean = sanitizeThemePrefs(saved);
          setPrefs(clean);
          applyServerColorScheme(clean.colorScheme);
        }
      } catch {
        pendingMigrationRef.current = legacy;
      } finally {
        migratingRef.current = false;
      }
    },
    [setPrefs, applyServerColorScheme],
  );

  // Load theme & colorScheme from server strictly once on mount (never stored in browser localStorage).
  useEffect(() => {
    let active = true;
    fetchServerTheme()
      .then(({ configured, prefs: serverPrefs }) => {
        if (!active) return;
        if (configured) {
          clearLegacyLocalTheme();
          pendingMigrationRef.current = null;
          setPrefs(serverPrefs);
          applyServerColorScheme(serverPrefs.colorScheme);
        } else {
          // One-time migration if the user already customized theme in legacy localStorage.
          const legacy = readLegacyLocalTheme();
          if (legacy) {
            pendingMigrationRef.current = legacy;
            setPrefs(legacy);
            applyServerColorScheme(legacy.colorScheme);
            if (authApiRef.current) {
              runPendingMigration(authApiRef.current);
            }
          }
        }
      })
      .catch(() => {
        // Offline / pre-boot fallback: keep defaults
      });
    return () => {
      active = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Once authenticated, migrate any legacy local theme once.
  useEffect(() => {
    if (!authApi) return;
    runPendingMigration(authApi);
  }, [authApi, runPendingMigration]);

  useEffect(
    () => () => {
      if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
    },
    [],
  );

  const persistToServer = useCallback(
    (nextPrefs, extra = {}, immediate = false) => {
      if (!authApi) return;
      if (saveTimerRef.current) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = 0;
      }
      const run = () => {
        authApi
          .request("/ui-theme", {
            method: "POST",
            body: toServerThemePayload(nextPrefs, extra),
          })
          .then((saved) => {
            if (saved && typeof saved === "object") {
              setPrefs((cur) => ({
                ...cur,
                hasWallpaper: Boolean(saved.hasWallpaper),
                wallpaperVersion: Number(saved.wallpaperVersion) || 0,
              }));
            }
          })
          .catch(() => {});
      };
      if (immediate) run();
      else saveTimerRef.current = window.setTimeout(run, 240);
    },
    [authApi, setPrefs],
  );

  const handleChangePrefs = useCallback(
    (next) => {
      setPrefs(next);
      persistToServer(next, {}, false);
    },
    [setPrefs, persistToServer],
  );

  const handleSchemeChange = useCallback(
    (nextScheme) => {
      const next = { ...prefsRef.current, colorScheme: nextScheme };
      setPrefs(next);
      persistToServer(next, { colorScheme: nextScheme }, true);
    },
    [setPrefs, persistToServer],
  );

  const handleUploadWallpaper = useCallback(
    async (blob) => {
      if (!authApi) throw new Error("请先登录设备");
      const saved = await authApi.request("/ui-theme/wallpaper", {
        method: "POST",
        body: blob,
        headers: { "Content-Type": blob.type || "image/jpeg" },
      });
      const clean = sanitizeThemePrefs(saved);
      setPrefs(clean);
      clearLegacyLocalTheme();
      return clean;
    },
    [authApi, setPrefs],
  );

  const handleClearWallpaper = useCallback(() => {
    const next = {
      ...prefsRef.current,
      bgMode: "none",
      bgDataUrl: "",
      hasWallpaper: false,
      wallpaperVersion: 0,
    };
    setPrefs(next);
    persistToServer(next, { bgMode: "none", clearWallpaper: true }, true);
  }, [setPrefs, persistToServer]);

  const handleResetPrefs = useCallback(() => {
    const next = { ...DEFAULT_THEME_PREFS };
    setPrefs(next);
    applyServerColorScheme("auto");
    persistToServer(next, { clearWallpaper: true }, true);
    clearLegacyLocalTheme();
  }, [setPrefs, applyServerColorScheme, persistToServer]);

  return (
    <>
      <ThemeBackdrop prefs={prefs} isDark={isDark} />
      <ToastHost />
      <App
        themePrefs={prefs}
        onOpenTheme={() => setDrawerOpen(true)}
        onSchemeChange={handleSchemeChange}
        onAuthApi={setAuthApi}
      />
      <ThemeStudioDrawer
        opened={drawerOpen}
        onClose={() => setDrawerOpen(false)}
        prefs={prefs}
        onChange={handleChangePrefs}
        onUploadWallpaper={handleUploadWallpaper}
        onClearWallpaper={handleClearWallpaper}
        onReset={handleResetPrefs}
        canSave={Boolean(authApi)}
        isDark={isDark}
      />
    </>
  );
}

function Root() {
  const [prefs, setPrefs] = useState(() => {
    const initial = { ...DEFAULT_THEME_PREFS };
    applyThemePrefsToDom(initial);
    return initial;
  });

  useEffect(() => {
    applyThemePrefsToDom(prefs);
  }, [prefs]);

  const mantineTheme = useMemo(
    () => buildMantineTheme(prefs),
    [prefs.accent, prefs.radius],
  );

  return (
    <MantineProvider
      theme={mantineTheme}
      defaultColorScheme="auto"
      colorSchemeManager={MEMORY_COLOR_SCHEME_MANAGER}
    >
      <MotionConfig
        reducedMotion="user"
        transition={{ type: "spring", stiffness: 380, damping: 32 }}
      >
        <ThemedShell prefs={prefs} setPrefs={setPrefs} />
      </MotionConfig>
    </MantineProvider>
  );
}

createRoot(document.getElementById("root")).render(<Root />);
