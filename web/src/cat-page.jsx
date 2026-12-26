import React, { useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import {
  ActionIcon,
  Alert,
  Badge,
  Box,
  Button,
  Code,
  Group,
  Loader,
  Modal,
  Progress,
  ScrollArea,
  SegmentedControl,
  Select,
  SimpleGrid,
  Stack,
  Switch,
  Table,
  Tabs,
  Text,
  TextInput,
  Tooltip,
} from "@mantine/core";
import {
  AlertTriangle,
  Cat,
  Database,
  Download,
  ExternalLink,
  FileCode2,
  Gauge,
  GitBranch,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  ScrollText,
  Settings2,
  ShieldCheck,
  Square,
  Trash2,
  Upload,
} from "lucide-react";
import { useOperation, usePageApi, useResource } from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { InfoGrid, Panel, notify } from "./ui.jsx";

const STATE_META = {
  running: { label: "运行中", color: "teal" },
  stopped: { label: "已停止", color: "gray" },
  missing_core: { label: "未安装核心", color: "orange" },
  missing_config: { label: "缺少配置", color: "orange" },
  error: { label: "启动异常", color: "red" },
};

const ROUTE_MODE_OPTIONS = [
  { value: "only_selected", label: "默认直连" },
  { value: "all_except_selected", label: "默认走养猫" },
];

const RULE_MODE_OPTIONS = [
  { value: "rule", label: "规则分流" },
  { value: "global", label: "全局代理" },
  { value: "direct", label: "全部直连" },
];

const PROXY_MODE_OPTIONS = [
  { value: "mixed", label: "混合透明（TCP REDIRECT + UDP TPROXY，推荐）" },
  { value: "redir", label: "轻量 TCP（仅 TCP REDIRECT，最省电）" },
  { value: "tproxy", label: "全 TPROXY（TCP + UDP TPROXY）" },
];

function normalizeMacInput(raw) {
  const cleaned = String(raw || "")
    .trim()
    .replaceAll("-", ":")
    .toLowerCase();
  return /^([0-9a-f]{2}:){5}[0-9a-f]{2}$/.test(cleaned) ? cleaned : "";
}

function clientConnLabel(c) {
  if (c.conn === "usb" || c.band === "USB") return "USB 有线";
  if (c.conn === "lan") return "有线 LAN";
  if (c.band === "5G") return "Wi-Fi 5GHz";
  if (c.band === "2.4G") return "Wi-Fi 2.4GHz";
  return "Wi-Fi";
}

function formatSize(bytes) {
  const n = Number(bytes || 0);
  if (n <= 0) return "0 B";
  if (n >= 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(2)} MB`;
  if (n >= 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${n} B`;
}

function formatUptime(sec) {
  const s = Math.max(0, Math.floor(Number(sec || 0)));
  if (!s) return "—";
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  if (d > 0) return `${d}天 ${h}时 ${m}分`;
  if (h > 0) return `${h}时 ${m}分`;
  if (m > 0) return `${m}分 ${r}秒`;
  return `${r}秒`;
}

function delayColor(ms) {
  if (!ms || ms <= 0) return "gray";
  if (ms < 180) return "teal";
  if (ms < 400) return "orange";
  return "red";
}

function escapeHtml(s) {
  return String(s || "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

function highlightYamlValue(raw) {
  // Split trailing inline comment (# preceded by whitespace outside quotes)
  let inSingle = false;
  let inDouble = false;
  let commentIdx = -1;
  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i];
    if (ch === "'" && !inDouble) inSingle = !inSingle;
    else if (ch === '"' && !inSingle && raw[i - 1] !== "\\") inDouble = !inDouble;
    else if (ch === "#" && !inSingle && !inDouble && (i === 0 || /\s/.test(raw[i - 1]))) {
      commentIdx = i;
      break;
    }
  }
  const valPart = commentIdx >= 0 ? raw.slice(0, commentIdx) : raw;
  const commentPart = commentIdx >= 0 ? raw.slice(commentIdx) : "";
  const lead = valPart.match(/^\s*/)?.[0] || "";
  const body = valPart.slice(lead.length);
  const trail = body.match(/\s*$/)?.[0] || "";
  const core = body.slice(0, body.length - trail.length);

  let rendered = "";
  if (!core) {
    rendered = escapeHtml(valPart);
  } else if (
    (core.startsWith('"') && core.endsWith('"')) ||
    (core.startsWith("'") && core.endsWith("'"))
  ) {
    rendered = `${escapeHtml(lead)}<span style="color:#e5a55d">${escapeHtml(core)}</span>${escapeHtml(trail)}`;
  } else if (/^(true|false|null|~|yes|no)$/i.test(core)) {
    rendered = `${escapeHtml(lead)}<span style="color:#c792ea;font-weight:600">${escapeHtml(core)}</span>${escapeHtml(trail)}`;
  } else if (/^-?\d+(\.\d+)?$/.test(core)) {
    rendered = `${escapeHtml(lead)}<span style="color:#7fdbca">${escapeHtml(core)}</span>${escapeHtml(trail)}`;
  } else if (/^https?:\/\//i.test(core)) {
    rendered = `${escapeHtml(lead)}<span style="color:#64b5f6;text-decoration:underline">${escapeHtml(core)}</span>${escapeHtml(trail)}`;
  } else if (core.startsWith("[") || core.startsWith("{")) {
    rendered = `${escapeHtml(lead)}<span style="color:#b2ccd6">${escapeHtml(core)}</span>${escapeHtml(trail)}`;
  } else {
    rendered = `${escapeHtml(lead)}<span style="color:#c3e88d">${escapeHtml(core)}</span>${escapeHtml(trail)}`;
  }

  if (commentPart) {
    rendered += `<span style="color:#697098;font-style:italic">${escapeHtml(commentPart)}</span>`;
  }
  return rendered;
}

function highlightYaml(source) {
  const text = String(source || "");
  if (!text) return "";
  const lines = text.split("\n");
  // Cap heavy tokenizing only on gigantic files (> 6000 lines) to keep typing silky smooth
  if (lines.length > 6000) {
    return escapeHtml(text);
  }
  return lines
    .map((line) => {
      if (!line) return "";
      const trimmed = line.trimStart();
      if (trimmed.startsWith("#")) {
        return `<span style="color:#697098;font-style:italic">${escapeHtml(line)}</span>`;
      }
      // List item with key: value  e.g. "  - name: foo"
      const listKeyMatch = line.match(/^(\s*)(-\s+)([^:#\s][^:#]*?)(:)(\s?.*)$/);
      if (listKeyMatch) {
        const [, indent, dash, key, colon, rest] = listKeyMatch;
        return `${escapeHtml(indent)}<span style="color:#c792ea;font-weight:700">${escapeHtml(dash)}</span><span style="color:#82aaff;font-weight:600">${escapeHtml(key)}</span><span style="color:#89ddff">${escapeHtml(colon)}</span>${highlightYamlValue(rest)}`;
      }
      // Plain list item  e.g. "  - DOMAIN-SUFFIX,google.com,Proxy"
      const listMatch = line.match(/^(\s*)(-\s+)(.*)$/);
      if (listMatch) {
        const [, indent, dash, rest] = listMatch;
        return `${escapeHtml(indent)}<span style="color:#c792ea;font-weight:700">${escapeHtml(dash)}</span>${highlightYamlValue(rest)}`;
      }
      // Mapping key: value
      const kvMatch = line.match(/^(\s*)([^:#\s][^:#]*?)(:)(\s?.*)$/);
      if (kvMatch) {
        const [, indent, key, colon, rest] = kvMatch;
        return `${escapeHtml(indent)}<span style="color:#82aaff;font-weight:600">${escapeHtml(key)}</span><span style="color:#89ddff">${escapeHtml(colon)}</span>${highlightYamlValue(rest)}`;
      }
      return escapeHtml(line);
    })
    .join("\n");
}

function YamlCodeEditor({ value, onChange, disabled, height = 340, placeholder }) {
  const preRef = useRef(null);
  const gutterRef = useRef(null);
  const taRef = useRef(null);

  const deferredValue = useDeferredValue(value);
  const highlighted = useMemo(() => highlightYaml(deferredValue), [deferredValue]);
  const lineCount = useMemo(() => Math.max(1, String(value || "").split("\n").length), [value]);
  const lineNumbers = useMemo(() => {
    const arr = new Array(lineCount);
    for (let i = 0; i < lineCount; i++) arr[i] = i + 1;
    return arr.join("\n");
  }, [lineCount]);

  const syncScroll = (e) => {
    const { scrollTop, scrollLeft } = e.currentTarget;
    if (preRef.current) {
      preRef.current.scrollTop = scrollTop;
      preRef.current.scrollLeft = scrollLeft;
    }
    if (gutterRef.current) {
      gutterRef.current.scrollTop = scrollTop;
    }
  };

  const handleKeyDown = (e) => {
    if (e.key === "Tab") {
      e.preventDefault();
      const el = e.currentTarget;
      const start = el.selectionStart;
      const end = el.selectionEnd;
      const next = `${value.slice(0, start)}  ${value.slice(end)}`;
      onChange(next);
      window.requestAnimationFrame(() => {
        if (taRef.current) {
          taRef.current.selectionStart = taRef.current.selectionEnd = start + 2;
        }
      });
    }
  };

  const sharedFont = {
    fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace",
    fontSize: "12px",
    lineHeight: "1.55",
    tabSize: 2,
  };

  return (
    <Box
      style={{
        display: "flex",
        height,
        borderRadius: "var(--mantine-radius-md)",
        border: "1px solid var(--zwrt-card-border, rgba(128,128,128,0.28))",
        background: "#111622",
        overflow: "hidden",
        position: "relative",
      }}
    >
      <Box
        ref={gutterRef}
        aria-hidden="true"
        style={{
          ...sharedFont,
          width: lineCount >= 1000 ? 48 : 38,
          flexShrink: 0,
          padding: "10px 8px 10px 4px",
          textAlign: "right",
          color: "rgba(148, 163, 184, 0.55)",
          background: "rgba(0, 0, 0, 0.22)",
          borderRight: "1px solid rgba(148, 163, 184, 0.14)",
          userSelect: "none",
          overflow: "hidden",
          whiteSpace: "pre",
        }}
      >
        {lineNumbers}
      </Box>
      <Box style={{ position: "relative", flex: 1, minWidth: 0, height: "100%" }}>
        <pre
          ref={preRef}
          aria-hidden="true"
          style={{
            ...sharedFont,
            margin: 0,
            padding: "10px 12px",
            position: "absolute",
            inset: 0,
            overflow: "hidden",
            whiteSpace: "pre",
            wordWrap: "normal",
            pointerEvents: "none",
            color: "#e2e8f0",
          }}
          dangerouslySetInnerHTML={{
            __html: highlighted ? `${highlighted}\n` : "",
          }}
        />
        <textarea
          ref={taRef}
          value={value}
          disabled={disabled}
          spellCheck={false}
          autoCapitalize="off"
          autoComplete="off"
          autoCorrect="off"
          placeholder={placeholder}
          onChange={(e) => onChange(e.currentTarget.value)}
          onScroll={syncScroll}
          onKeyDown={handleKeyDown}
          style={{
            ...sharedFont,
            position: "absolute",
            inset: 0,
            width: "100%",
            height: "100%",
            margin: 0,
            padding: "10px 12px",
            border: "none",
            outline: "none",
            resize: "none",
            background: "transparent",
            color: "transparent",
            caretColor: "#f8fafc",
            whiteSpace: "pre",
            overflowWrap: "normal",
            overflow: "auto",
            WebkitTextFillColor: "transparent",
          }}
        />
      </Box>
    </Box>
  );
}

export function CatPage() {
  const api = usePageApi();
  const op = useOperation();
  const resource = useResource(() => api.request("/cat"), []);
  const stateRes = useResource(() => api.request("/state").catch(() => null), []);
  const data = resource.data;
  const cfg = data?.config;

  const [proxiesData, setProxiesData] = useState(null);
  const [proxiesLoading, setProxiesLoading] = useState(false);
  const [delays, setDelays] = useState({});
  const [testingGroup, setTestingGroup] = useState("");
  const [testingNode, setTestingNode] = useState("");

  // Split-client manual MAC inputs
  const [manualMac, setManualMac] = useState("");
  const [manualName, setManualName] = useState("");

  // Subscription / YAML / Core / Data inputs
  const [subUrl, setSubUrl] = useState("");
  const [subName, setSubName] = useState("");
  const [subUa, setSubUa] = useState("");
  const [formInit, setFormInit] = useState(false);

  const [coreUrl, setCoreUrl] = useState("");
  const [mirror, setMirror] = useState("auto");
  const [installingPreset, setInstallingPreset] = useState("");
  const [resolvingManual, setResolvingManual] = useState("");
  const [dataName, setDataName] = useState("Country.mmdb");
  const [dataUrl, setDataUrl] = useState("");

  const [yamlModalOpen, setYamlModalOpen] = useState(false);
  const [yamlDraft, setYamlDraft] = useState("");
  const [yamlSaved, setYamlSaved] = useState("");
  const [yamlLoading, setYamlLoading] = useState(false);
  const [yamlDownloading, setYamlDownloading] = useState(false);
  const [clientsRefreshing, setClientsRefreshing] = useState(false);

  const [logs, setLogs] = useState([]);
  const [logsLoading, setLogsLoading] = useState(false);
  const [activeTab, setActiveTab] = useState("config");

  const coreInputRef = useRef(null);
  const yamlInputRef = useRef(null);
  const dataInputRef = useRef(null);

  useEffect(() => {
    if (!cfg || formInit) return;
    setSubUrl(cfg.subscription_url || "");
    setSubName(cfg.subscription_name || "");
    setSubUa(cfg.subscription_ua || "");
    setFormInit(true);
  }, [cfg, formInit]);

  const loadProxies = async (silent = false) => {
    if (!silent) setProxiesLoading(true);
    try {
      const res = await api.request("/cat/proxies");
      setProxiesData(res);
    } catch {
      if (!silent) setProxiesData(null);
    } finally {
      if (!silent) setProxiesLoading(false);
    }
  };

  const loadLogs = async () => {
    setLogsLoading(true);
    try {
      const res = await api.request("/cat/logs");
      setLogs(Array.isArray(res?.lines) ? res.lines : []);
    } catch {
      setLogs([]);
    } finally {
      setLogsLoading(false);
    }
  };

  useEffect(() => {
    if (data?.running) {
      void loadProxies(true);
    } else {
      setProxiesData(null);
    }
  }, [data?.running, data?.pid]);

  const loadYamlContent = async () => {
    setYamlLoading(true);
    try {
      const res = await api.request("/cat/yaml", { timeout: 60000 });
      const text = res?.content || "";
      // Let the modal spinner paint cleanly before committing a large YAML into the editor
      await new Promise((resolve) => window.requestAnimationFrame(() => resolve()));
      setYamlDraft(text);
      setYamlSaved(text);
    } catch (e) {
      setYamlDraft("");
      setYamlSaved("");
      notify("加载配置失败", String(e?.message || e), "red");
    } finally {
      setYamlLoading(false);
    }
  };

  useEffect(() => {
    if (activeTab === "logs") {
      void loadLogs();
    }
  }, [activeTab]);

  // 3s auto-refresh for LAN client list in Split Strategy panel
  useEffect(() => {
    const id = window.setInterval(() => {
      if (!op.busy && document.visibilityState === "visible") {
        void stateRes.refresh();
      }
    }, 3000);
    return () => window.clearInterval(id);
  }, [op.busy]);

  const handleRefreshClients = async () => {
    setClientsRefreshing(true);
    try {
      await Promise.all([stateRes.refresh(), resource.refresh()]);
    } finally {
      setClientsRefreshing(false);
    }
  };

  const prevDlActive = useRef(false);

  // Fast 1s polling while background download is active; 10s steady while enabled
  useEffect(() => {
    const dlActive = Boolean(data?.download?.active);
    if (prevDlActive.current && !dlActive) {
      if (data?.download?.stage === "done") {
        notify("下载安装完成", data.download.label || "已完成");
      } else if (data?.download?.stage === "error" && data?.download?.error) {
        notify("下载失败", data.download.error, "red");
      }
    }
    prevDlActive.current = dlActive;

    if (!dlActive && !data?.enabled) return;
    const ms = dlActive ? 1000 : 10000;
    const id = window.setInterval(() => {
      if (!op.busy && document.visibilityState === "visible") {
        void resource.refresh();
      }
    }, ms);
    return () => window.clearInterval(id);
  }, [data?.enabled, data?.download?.active, data?.download?.stage, op.busy]);

  const updateConfig = async (payload, okMsg) => {
    await op.run(
      async () => {
        const next = await api.request("/cat/config", {
          method: "POST",
          body: payload,
        });
        resource.setData(next);
        if (next?.running) {
          window.setTimeout(() => void loadProxies(true), 700);
        }
        return next;
      },
      { write: true, message: okMsg },
    );
  };

  const handleToggleEnabled = async (enable) => {
    await updateConfig(
      { enabled: enable },
      enable ? "养猫核心已启动，分流规则已生效" : "养猫核心已停止，防火墙规则已清理",
    );
  };

  const handleRestart = async () => {
    await op.run(
      async () => {
        const next = await api.request("/cat/restart", { method: "POST" });
        resource.setData(next);
        if (next?.running) {
          window.setTimeout(() => void loadProxies(true), 700);
        }
        return next;
      },
      { write: true, message: "养猫核心已重启" },
    );
  };

  const handleRuleModeChange = async (mode) => {
    await op.run(
      async () => {
        const next = await api.request("/cat/mode", {
          method: "POST",
          body: { mode },
        });
        resource.setData(next);
        return next;
      },
      { write: true, message: "运行模式已切换" },
    );
  };

  const handleSelectProxy = async (group, name) => {
    await op.run(
      async () => {
        await api.request("/cat/proxies/select", {
          method: "POST",
          body: { group, name },
        });
        await loadProxies(true);
      },
      { write: true, message: `已切换「${group}」→ ${name}` },
    );
  };

  const handleTestDelay = async (name) => {
    setTestingNode(name);
    try {
      const res = await api.request("/cat/proxies/delay", {
        method: "POST",
        body: { name },
      });
      setDelays((prev) => ({
        ...prev,
        [name]: Number(res?.delay || 0),
      }));
    } catch {
      setDelays((prev) => ({ ...prev, [name]: -1 }));
    } finally {
      setTestingNode("");
    }
  };

  const handleTestGroupDelays = async (groupName, members) => {
    if (!members?.length) return;
    setTestingGroup(groupName);
    try {
      const list = members.slice(0, 30);
      for (let i = 0; i < list.length; i += 4) {
        const batch = list.slice(i, i + 4);
        await Promise.all(
          batch.map(async (node) => {
            try {
              const res = await api.request("/cat/proxies/delay", {
                method: "POST",
                body: { name: node },
              });
              setDelays((prev) => ({
                ...prev,
                [node]: Number(res?.delay || 0),
              }));
            } catch {
              setDelays((prev) => ({ ...prev, [node]: -1 }));
            }
          }),
        );
      }
      notify("测速完成", `已完成「${groupName}」延迟测试`);
    } finally {
      setTestingGroup("");
    }
  };

  // --- Client MAC split management ---
  const routeMode =
    cfg?.route_mode === "all_except_selected"
      ? "all_except_selected"
      : "only_selected";
  const onlySelected = routeMode === "only_selected";
  const savedClients = Array.isArray(cfg?.proxy_clients) ? cfg.proxy_clients : [];
  const savedMacSet = new Set(savedClients.map((c) => c.mac.toLowerCase()));

  const onlineList = Array.isArray(stateRes.data?.clients?.list)
    ? stateRes.data.clients.list
    : [];
  const mergedClients = [];
  const seenMacs = new Set();
  for (const c of onlineList) {
    const mac = normalizeMacInput(c.mac);
    if (!mac || seenMacs.has(mac)) continue;
    seenMacs.add(mac);
    const saved = savedClients.find((x) => x.mac.toLowerCase() === mac);
    mergedClients.push({
      mac,
      name: saved?.name || c.hostname || c.name || "未命名设备",
      ip: c.ip || "",
      conn: clientConnLabel(c),
      online: true,
    });
  }
  for (const s of savedClients) {
    const mac = normalizeMacInput(s.mac);
    if (!mac || seenMacs.has(mac)) continue;
    seenMacs.add(mac);
    mergedClients.push({
      mac,
      name: s.name || "已保存设备",
      ip: "",
      conn: "离线",
      online: false,
    });
  }

  const toggleClientSplit = async (mac, name) => {
    const norm = normalizeMacInput(mac);
    if (!norm) return;
    const exists = savedMacSet.has(norm);
    const nextList = exists
      ? savedClients.filter((c) => c.mac.toLowerCase() !== norm)
      : [...savedClients, { mac: norm, name: name || "" }];
    const willGoCat = onlySelected ? !exists : exists;
    await updateConfig(
      { proxy_clients: nextList },
      willGoCat
        ? `已将 ${name || norm} 切至养猫代理（新连接即时生效）`
        : `已将 ${name || norm} 切回直连（新连接即时生效）`,
    );
  };

  const handleAddManualClient = async () => {
    const norm = normalizeMacInput(manualMac);
    if (!norm) {
      notify("MAC 格式无效", "请输入形如 aa:bb:cc:dd:ee:ff 的 MAC 地址", "red");
      return;
    }
    if (savedMacSet.has(norm)) {
      notify("设备已在列表中", norm, "orange");
      return;
    }
    const nextList = [
      ...savedClients,
      { mac: norm, name: manualName.trim() || "手动添加" },
    ];
    await updateConfig({ proxy_clients: nextList }, `已添加设备 ${norm}`);
    setManualMac("");
    setManualName("");
  };

  // --- Core / YAML / Subscription / Data actions ---
  const handleUploadCore = async (file) => {
    if (!file) return;
    await op.run(
      async () => {
        const next = await api.request("/cat/core/upload", {
          method: "POST",
          body: file,
          timeout: 180000,
          headers: { "Content-Type": "application/octet-stream" },
        });
        resource.setData(next);
        return next;
      },
      { write: true, message: "养猫核心已安装并校验通过" },
    );
  };

  const handleFetchCore = async () => {
    if (!coreUrl.trim()) {
      notify("请填写下载地址", "请输入 ARMv7 核心二进制或 .gz/.tar.gz 链接", "orange");
      return;
    }
    await op.run(
      async () => {
        await api.request("/cat/core/fetch", {
          method: "POST",
          body: { url: coreUrl.trim() },
        });
        setCoreUrl("");
        await resource.refresh();
      },
      { write: true, message: "已开始下载核心" },
    );
  };

  const handleManualDownloadPreset = async (kind, presetId) => {
    const key = `${kind}:${presetId}`;
    setResolvingManual(key);
    try {
      const endpoint =
        kind === "core" ? "/cat/core/preset-url" : "/cat/data/preset-url";
      const res = await api.request(endpoint, {
        method: "POST",
        body: { preset_id: presetId, mirror },
      });
      if (!res?.url) throw new Error("未获取到下载地址");
      const a = document.createElement("a");
      a.href = res.url;
      a.target = "_blank";
      a.rel = "noopener noreferrer";
      if (res.filename) a.download = res.filename;
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      notify("已触发浏览器下载", "下载完成后可在下方直接上传安装");
    } catch (e) {
      notify("获取下载链接失败", String(e?.message || e), "red");
    } finally {
      setResolvingManual("");
    }
  };

  const handleInstallCorePreset = async (presetId, label) => {
    setInstallingPreset(presetId);
    try {
      await op.run(
        async () => {
          await api.request("/cat/core/install-preset", {
            method: "POST",
            body: { preset_id: presetId, mirror },
          });
          await resource.refresh();
        },
        { write: true, message: `已开始下载：${label}` },
      );
    } finally {
      setInstallingPreset("");
    }
  };

  const handleInstallDataPreset = async (presetId, label) => {
    setInstallingPreset(presetId);
    try {
      await op.run(
        async () => {
          await api.request("/cat/data/install-preset", {
            method: "POST",
            body: { preset_id: presetId, mirror },
          });
          await resource.refresh();
        },
        { write: true, message: `已开始下载：${label}` },
      );
    } finally {
      setInstallingPreset("");
    }
  };

  const handleInstallLitePack = async () => {
    setInstallingPreset("lite_pack");
    try {
      await op.run(
        async () => {
          await api.request("/cat/data/install-lite-pack", {
            method: "POST",
            body: { mirror },
          });
          await resource.refresh();
        },
        { write: true, message: "已开始下载精简规则库三件套" },
      );
    } finally {
      setInstallingPreset("");
    }
  };

  const handleRemoveCore = async () => {
    await op.run(
      async () => {
        const next = await api.request("/cat/core/remove", { method: "POST" });
        resource.setData(next);
        return next;
      },
      { write: true, message: "已移除养猫核心" },
    );
  };

  const handleFetchSubscription = async () => {
    if (!subUrl.trim()) {
      notify("请填写订阅链接", "请输入有效的 HTTP(S) YAML 订阅地址", "orange");
      return;
    }
    await op.run(
      async () => {
        const next = await api.request("/cat/subscription/fetch", {
          method: "POST",
          timeout: 60000,
          body: {
            url: subUrl.trim(),
            name: subName.trim() || undefined,
            user_agent: subUa.trim() || undefined,
          },
        });
        resource.setData(next);
        if (next?.running) {
          window.setTimeout(() => void loadProxies(true), 700);
        }
        return next;
      },
      { write: true, message: "订阅配置已拉取并保存" },
    );
  };

  const handleUploadYaml = async (file) => {
    if (!file) return;
    await op.run(
      async () => {
        const next = await api.request("/cat/yaml/upload", {
          method: "POST",
          body: file,
          timeout: 60000,
          headers: { "Content-Type": "text/plain; charset=utf-8" },
        });
        resource.setData(next);
        if (next?.running) {
          window.setTimeout(() => void loadProxies(true), 700);
        }
        return next;
      },
      { write: true, message: "YAML 规则配置已导入" },
    );
  };

  const triggerYamlDownload = (content) => {
    const rawName = String(cfg?.subscription_name || "config")
      .trim()
      .replace(/[\\/:*?"<>|\s]+/g, "_")
      .slice(0, 48);
    const filename = `${rawName || "config"}.yaml`;
    const blob = new Blob([content], { type: "text/yaml;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = filename;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
    notify("开始下载配置", filename);
  };

  const handleDownloadYaml = async (directContent) => {
    if (typeof directContent === "string" && directContent.length > 0) {
      triggerYamlDownload(directContent);
      return;
    }
    setYamlDownloading(true);
    try {
      const res = await api.request("/cat/yaml", { timeout: 60000 });
      const content = res?.content || "";
      if (!content) {
        notify("暂无可下载配置", "当前尚未导入 YAML 配置文件", "orange");
        return;
      }
      triggerYamlDownload(content);
    } catch (e) {
      notify("下载配置失败", String(e?.message || e), "red");
    } finally {
      setYamlDownloading(false);
    }
  };

  const openYamlEditor = async () => {
    setYamlDraft("");
    setYamlSaved("");
    setYamlModalOpen(true);
    await loadYamlContent();
  };

  const saveYamlDraft = async () => {
    await op.run(
      async () => {
        const blob = new Blob([yamlDraft], { type: "text/plain; charset=utf-8" });
        const next = await api.request("/cat/yaml/upload", {
          method: "POST",
          body: blob,
          timeout: 60000,
          headers: { "Content-Type": "text/plain; charset=utf-8" },
        });
        resource.setData(next);
        setYamlSaved(yamlDraft);
        setYamlModalOpen(false);
        if (next?.running) {
          window.setTimeout(() => void loadProxies(true), 700);
        }
        return next;
      },
      { write: true, message: "YAML 配置已保存" },
    );
  };

  const handleUploadDataFile = async (file) => {
    if (!file) return;
    const safeName = file.name.trim();
    await op.run(
      async () => {
        const next = await api.request(
          `/cat/data/upload/${encodeURIComponent(safeName)}`,
          {
            method: "POST",
            body: file,
            timeout: 180000,
            headers: { "Content-Type": "application/octet-stream" },
          },
        );
        resource.setData(next);
        return next;
      },
      { write: true, message: `已上传数据文件 ${safeName}` },
    );
  };

  const handleFetchDataFile = async () => {
    if (!dataName.trim() || !dataUrl.trim()) {
      notify("请填写文件名与链接", "例如 Country.mmdb 与 HTTPS 下载地址", "orange");
      return;
    }
    await op.run(
      async () => {
        const next = await api.request("/cat/data/fetch", {
          method: "POST",
          body: { name: dataName.trim(), url: dataUrl.trim() },
        });
        resource.setData(next);
        setDataUrl("");
        return next;
      },
      { write: true, message: `已下载数据文件 ${dataName.trim()}` },
    );
  };

  const handleDeleteDataFile = async (name) => {
    await op.run(
      async () => {
        const next = await api.request("/cat/data/delete", {
          method: "POST",
          body: { name },
        });
        resource.setData(next);
        return next;
      },
      { write: true, message: `已删除 ${name}` },
    );
  };

  // Extract selectable groups from controller response
  const proxyMap = proxiesData?.proxies || {};
  const proxyGroups = Object.entries(proxyMap)
    .filter(([, info]) => {
      const t = String(info?.type || "");
      return (
        Array.isArray(info?.all) &&
        info.all.length > 0 &&
        ["Selector", "URLTest", "Fallback", "LoadBalance"].includes(t)
      );
    })
    .map(([name, info]) => ({
      name,
      type: info.type,
      now: info.now || "",
      all: info.all || [],
      selectable: info.type === "Selector",
    }));

  const stMeta = STATE_META[data?.state] || STATE_META.stopped;
  const canStart = Boolean(data?.core?.installed && data?.yaml?.installed);
  const dl = data?.download;
  const dlActive = Boolean(dl?.active);

  const renderDownloadBanner = () => {
    if (!dl || (!dl.active && dl.stage !== "error")) return null;
    if (dl.stage === "error" && dl.error) {
      return (
        <Alert color="red" variant="light" icon={<AlertTriangle size={16} />} title={`下载失败：${dl.label || ""}`}>
          {dl.error}
        </Alert>
      );
    }
    const stageText =
      dl.stage === "resolving"
        ? "正在解析下载源…"
        : dl.stage === "installing"
          ? "正在校验并安装…"
          : dl.total_bytes > 0
            ? `正在下载 ${formatSize(dl.downloaded_bytes)} / ${formatSize(dl.total_bytes)} (${dl.percent}%)`
            : `正在下载 ${formatSize(dl.downloaded_bytes)}…`;
    return (
      <Box
        p="sm"
        style={{
          borderRadius: "var(--mantine-radius-md)",
          border: "1px solid var(--mantine-color-blue-5)",
          background: "rgba(34, 139, 230, 0.08)",
        }}
      >
        <Stack gap={6}>
          <Group justify="space-between">
            <Text size="xs" fw={600}>
              正在下载：{dl.label}
            </Text>
            <Text size="xs" c="dimmed">
              {stageText}
            </Text>
          </Group>
          <Progress
            value={dl.stage === "installing" ? 100 : dl.total_bytes > 0 ? dl.percent : 100}
            animated
            striped={dl.stage !== "downloading" || dl.total_bytes === 0}
          />
        </Stack>
      </Box>
    );
  };

  return (
    <Stack>
      <LoadState resource={resource}>
        {/* 1. 运行状态总览 */}
        <Panel
          title="运行状态"
          icon={Cat}
          right={
            <Group gap="xs" wrap="nowrap">
              <Badge size="sm" color={stMeta.color} variant="light">
                {stMeta.label}
              </Badge>
              <RefreshButton
                resource={resource}
                disabled={op.busy}
                onAfter={() => {
                  void stateRes.refresh();
                  if (data?.running) void loadProxies(true);
                }}
              />
            </Group>
          }
        >
          <Stack gap="md">
            <Group justify="space-between" wrap="wrap" gap="sm">
              <Group gap="sm">
                <Switch
                  size="md"
                  label="启用养猫透明分流"
                  checked={Boolean(data?.enabled)}
                  disabled={op.busy || (!data?.enabled && !canStart)}
                  onChange={(e) => void handleToggleEnabled(e.currentTarget.checked)}
                />
                {!canStart && !data?.enabled && (
                  <Text size="xs" c="orange">
                    {!data?.core?.installed
                      ? "请先在下方上传或下载 ARMv7 核心"
                      : "请先在下方导入订阅或上传 YAML 配置"}
                  </Text>
                )}
              </Group>
              <Group gap="xs">
                {data?.running ? (
                  <>
                    <Button
                      size="xs"
                      variant="light"
                      leftSection={<RotateCw size={14} />}
                      loading={op.busy}
                      onClick={() => void handleRestart()}
                    >
                      重启核心
                    </Button>
                    <Button
                      size="xs"
                      color="red"
                      variant="light"
                      leftSection={<Square size={14} />}
                      loading={op.busy}
                      onClick={() => void handleToggleEnabled(false)}
                    >
                      停止
                    </Button>
                  </>
                ) : (
                  <Button
                    size="xs"
                    leftSection={<Play size={14} />}
                    disabled={!canStart}
                    loading={op.busy}
                    onClick={() => void handleToggleEnabled(true)}
                  >
                    启动
                  </Button>
                )}
              </Group>
            </Group>

            {renderDownloadBanner()}

            {data?.last_error && (
              <Alert
                color="red"
                variant="light"
                icon={<AlertTriangle size={16} />}
                title="运行提示"
              >
                {data.last_error}
              </Alert>
            )}

            <InfoGrid
              items={[
                [
                  "核心状态",
                  data?.running
                    ? `PID ${data.pid} · ${(Number(data.rss_kb || 0) / 1024).toFixed(1)} MB`
                    : data?.core?.installed
                      ? `已安装 ${data.core.version || ""} (${formatSize(data.core.bytes)})`
                      : "未安装",
                ],
                ["运行时长", formatUptime(data?.uptime_s)],
                [
                  "分流规则",
                  data?.firewall_active
                    ? `表 ${data.isolation?.route_table} · ${data.isolation?.chain_prefix}`
                    : "未启用",
                ],
                [
                  "监听端口",
                  `混合 :${data?.ports?.mixed || 7890} · 透明 :${data?.ports?.redir || 7892}/${data?.ports?.tproxy || 7893} · DNS :${data?.ports?.dns || 1053}`,
                ],
              ]}
            />

            <Group justify="space-between" align="center" wrap="wrap" gap="xs">
              <Text size="xs" fw={600} c="dimmed">
                分流模式
              </Text>
              <SegmentedControl
                size="xs"
                withItemsBorders={false}
                value={cfg?.rule_mode || "rule"}
                disabled={op.busy}
                onChange={(v) => void handleRuleModeChange(v)}
                data={RULE_MODE_OPTIONS}
                style={{ flex: "1 1 220px", maxWidth: 320 }}
              />
            </Group>
          </Stack>
        </Panel>

        {/* 2. 节点策略（运行时显示） */}
        {data?.running && (
          <Panel
            title="节点策略"
            icon={Gauge}
            right={
              <Button
                size="xs"
                variant="light"
                leftSection={<RefreshCw size={14} />}
                loading={proxiesLoading}
                onClick={() => void loadProxies(false)}
              >
                刷新节点
              </Button>
            }
          >
            {proxyGroups.length === 0 ? (
              <Text size="sm" c="dimmed">
                {proxiesLoading
                  ? "正在读取核心节点列表…"
                  : "暂未读取到策略组（核心刚启动时可稍候点击刷新）。"}
              </Text>
            ) : (
              <ScrollArea.Autosize mah={360} offsetScrollbars type="auto">
                <Stack gap="sm">
                  {proxyGroups.map((grp) => (
                    <Box
                      key={grp.name}
                      p="sm"
                      style={{
                        borderRadius: "var(--mantine-radius-md)",
                        border: "1px solid var(--zwrt-card-border, rgba(128,128,128,0.2))",
                      }}
                    >
                      <Group justify="space-between" mb="xs" wrap="wrap" gap="xs">
                        <Group gap={6} wrap="wrap" style={{ minWidth: 0, flex: 1 }}>
                          <Text fw={600} size="sm" truncate>
                            {grp.name}
                          </Text>
                          <Badge size="xs" variant="light" color="blue">
                            {grp.type}
                          </Badge>
                          {grp.now && (
                            <Badge size="xs" variant="filled" color="teal" maw={180}>
                              当前：{grp.now}
                            </Badge>
                          )}
                        </Group>
                        <Button
                          size="compact-xs"
                          variant="light"
                          loading={testingGroup === grp.name}
                          disabled={Boolean(testingGroup)}
                          style={{ flexShrink: 0 }}
                          onClick={() => void handleTestGroupDelays(grp.name, grp.all)}
                        >
                          批量测速
                        </Button>
                      </Group>
                      <ScrollArea.Autosize mah={180} offsetScrollbars type="auto">
                        <SimpleGrid cols={{ base: 1, xs: 2, sm: 3, md: 4 }} spacing="xs">
                          {grp.all.map((node) => {
                            const active = grp.now === node;
                            const lastHistory =
                              proxyMap[node]?.history?.[
                                (proxyMap[node]?.history?.length || 1) - 1
                              ]?.delay;
                            const ms =
                              delays[node] !== undefined ? delays[node] : lastHistory;
                            return (
                              <Box
                                key={node}
                                p="xs"
                                onClick={() => {
                                  if (grp.selectable && !op.busy && !active) {
                                    void handleSelectProxy(grp.name, node);
                                  }
                                }}
                                style={{
                                  cursor: grp.selectable ? "pointer" : "default",
                                  borderRadius: "var(--mantine-radius-sm)",
                                  border: active
                                    ? "1px solid var(--mantine-color-teal-5)"
                                    : "1px solid var(--zwrt-card-border, rgba(128,128,128,0.18))",
                                  background: active
                                    ? "rgba(18, 184, 134, 0.12)"
                                    : "transparent",
                                }}
                              >
                                <Group justify="space-between" wrap="nowrap" gap={4}>
                                  <Text size="xs" fw={active ? 600 : 400} truncate>
                                    {node}
                                  </Text>
                                  <Tooltip label="点击测试延迟">
                                    <Badge
                                      size="xs"
                                      variant="light"
                                      color={delayColor(ms)}
                                      style={{ cursor: "pointer", flexShrink: 0 }}
                                      onClick={(e) => {
                                        e.stopPropagation();
                                        void handleTestDelay(node);
                                      }}
                                    >
                                      {testingNode === node
                                        ? "..."
                                        : ms > 0
                                          ? `${ms}ms`
                                          : ms === -1 || ms === 0
                                            ? "超时"
                                            : "测速"}
                                    </Badge>
                                  </Tooltip>
                                </Group>
                              </Box>
                            );
                          })}
                        </SimpleGrid>
                      </ScrollArea.Autosize>
                    </Box>
                  ))}
                </Stack>
              </ScrollArea.Autosize>
            )}
          </Panel>
        )}

        {/* 3. 设备分流策略 */}
        <Panel
          title="分流策略"
          icon={GitBranch}
          right={
            <Group gap="xs" wrap="nowrap">
              <Badge
                size="sm"
                variant="light"
                color={savedClients.length > 0 ? "teal" : "gray"}
              >
                {onlySelected
                  ? `${savedClients.length} 台走养猫`
                  : `${savedClients.length} 台直连`}
              </Badge>
              <Button
                size="compact-xs"
                variant="default"
                leftSection={<RefreshCw size={12} />}
                loading={clientsRefreshing}
                disabled={op.busy}
                onClick={() => void handleRefreshClients()}
                style={{ flexShrink: 0 }}
              >
                刷新
              </Button>
            </Group>
          }
        >
          <Stack gap="md">
            <SegmentedControl
              fullWidth
              size="xs"
              withItemsBorders={false}
              value={routeMode}
              disabled={op.busy}
              onChange={(v) =>
                void updateConfig(
                  { route_mode: v },
                  v === "only_selected"
                    ? "已切为：仅指定设备走养猫"
                    : "已切为：默认全网走养猫（指定设备直连）",
                )
              }
              data={ROUTE_MODE_OPTIONS}
            />

            <Stack gap={4}>
              <Text size="xs" c="dimmed">
                {onlySelected
                  ? "当前为「默认直连」：仅下方标记为「走养猫」的设备会经过代理，其余设备直接正常上网。切换即时生效，并按设备 MAC 持久化记忆，重连 Wi-Fi 或重启后自动保持。"
                  : "当前为「默认走养猫」：局域网设备默认经过代理，可在下方将指定设备设为「直连」。设置按设备 MAC 持久化记忆，重连 Wi-Fi 或重启后自动保持。"}
              </Text>
              <Text size="xs" c="dimmed">
                与 Wi-Fi 中继同开说明：养猫核心同时只共用一个出站口（中继为「默认走中继」或开启下方「养猫出站优先走中继」时走中继出口，否则走蜂窝出口），不支持同时让一台走猫设备走中继、另一台走猫设备走蜂窝；直连设备不受影响，广告过滤照常生效。
              </Text>
            </Stack>

            {mergedClients.length === 0 ? (
              <Text size="xs" c="dimmed" ta="center" py="sm">
                暂未检测到局域网客户端，也可在下方按 MAC 手动添加。
              </Text>
            ) : (
              <Table.ScrollContainer minWidth={540}>
                <Table striped highlightOnHover verticalSpacing="xs" fz="xs">
                  <Table.Thead>
                    <Table.Tr>
                      <Table.Th>设备名称 / MAC</Table.Th>
                      <Table.Th>IP / 状态</Table.Th>
                      <Table.Th>当前出口</Table.Th>
                      <Table.Th ta="right">分流操作</Table.Th>
                    </Table.Tr>
                  </Table.Thead>
                  <Table.Tbody>
                    {mergedClients.map((c) => {
                      const inList = savedMacSet.has(c.mac);
                      const goesCat = onlySelected ? inList : !inList;
                      const isWired = c.conn === "USB 有线" || c.conn === "有线 LAN";
                      return (
                        <Table.Tr key={c.mac}>
                          <Table.Td>
                            <Group gap={6} wrap="nowrap">
                              <Text size="xs" fw={600}>
                                {c.name}
                              </Text>
                              {c.online ? (
                                <Badge
                                  size="xs"
                                  variant="light"
                                  color={isWired ? "indigo" : "teal"}
                                >
                                  {c.conn}
                                </Badge>
                              ) : (
                                <Badge size="xs" variant="light" color="gray">
                                  离线
                                </Badge>
                              )}
                            </Group>
                            <Text fz={10} c="dimmed" ff="monospace">
                              {c.mac}
                            </Text>
                          </Table.Td>
                          <Table.Td>
                            <Text size="xs" ff="monospace">
                              {c.ip || "—"}
                            </Text>
                          </Table.Td>
                          <Table.Td>
                            <Badge
                              size="xs"
                              variant="light"
                              color={goesCat ? "violet" : "teal"}
                            >
                              {goesCat ? "走养猫" : "直连"}
                            </Badge>
                          </Table.Td>
                          <Table.Td ta="right">
                            <Button
                              size="compact-xs"
                              variant={inList ? "light" : "default"}
                              color={
                                inList
                                  ? onlySelected
                                    ? "violet"
                                    : "teal"
                                  : undefined
                              }
                              disabled={op.busy}
                              onClick={() => void toggleClientSplit(c.mac, c.name)}
                            >
                              {goesCat ? "改为直连" : "切走养猫"}
                            </Button>
                          </Table.Td>
                        </Table.Tr>
                      );
                    })}
                  </Table.Tbody>
                </Table>
              </Table.ScrollContainer>
            )}

            <Group align="flex-end" gap="xs" wrap="wrap">
              <TextInput
                size="xs"
                label="手动添加设备 MAC"
                placeholder="aa:bb:cc:dd:ee:ff"
                value={manualMac}
                onChange={(e) => setManualMac(e.currentTarget.value)}
                style={{ flex: "1 1 180px" }}
              />
              <TextInput
                size="xs"
                label="备注名（可选）"
                placeholder="如：我的手机"
                value={manualName}
                onChange={(e) => setManualName(e.currentTarget.value)}
                style={{ flex: "1 1 140px" }}
              />
              <Button
                size="xs"
                variant="light"
                leftSection={<Plus size={14} />}
                disabled={op.busy}
                onClick={() => void handleAddManualClient()}
              >
                添加到名单
              </Button>
            </Group>

            {/* 透明拦截高级选项 */}
            <SimpleGrid cols={{ base: 1, sm: 2 }} spacing="sm" pt="xs">
              <Select
                size="xs"
                label="透明拦截方式"
                value={cfg?.proxy_mode || "mixed"}
                allowDeselect={false}
                disabled={op.busy}
                data={PROXY_MODE_OPTIONS}
                onChange={(v) =>
                  v && void updateConfig({ proxy_mode: v }, "透明拦截方式已更新")
                }
              />
              <Stack gap="xs" justify="flex-end">
                <Switch
                  size="xs"
                  label="劫持走养猫设备的 DNS（53 → 1053，不影响其他设备广告过滤）"
                  checked={cfg?.hijack_dns !== false}
                  disabled={op.busy}
                  onChange={(e) =>
                    void updateConfig(
                      { hijack_dns: e.currentTarget.checked },
                      "DNS 劫持设置已保存",
                    )
                  }
                />
                <Switch
                  size="xs"
                  label="阻断走养猫设备的 IPv6 防泄漏（直连设备保留原生 5G IPv6）"
                  checked={cfg?.block_ipv6_leak !== false}
                  disabled={op.busy || Boolean(cfg?.ipv6_proxy)}
                  onChange={(e) =>
                    void updateConfig(
                      { block_ipv6_leak: e.currentTarget.checked },
                      "IPv6 防泄漏设置已保存",
                    )
                  }
                />
                <Switch
                  size="xs"
                  label="启用 IPv6 透明代理（实验性）"
                  checked={Boolean(cfg?.ipv6_proxy)}
                  disabled={op.busy}
                  onChange={(e) =>
                    void updateConfig(
                      { ipv6_proxy: e.currentTarget.checked },
                      "IPv6 透明代理设置已保存",
                    )
                  }
                />
                <Switch
                  size="xs"
                  label="开放局域网混合代理端口（HTTP/SOCKS5 :7890）"
                  checked={cfg?.allow_lan_mixed !== false}
                  disabled={op.busy}
                  onChange={(e) =>
                    void updateConfig(
                      { allow_lan_mixed: e.currentTarget.checked },
                      "局域网端口设置已保存",
                    )
                  }
                />
                <Switch
                  size="xs"
                  label="中继已连接时，养猫出站优先走 Wi-Fi 中继（断线自动回切蜂窝）"
                  checked={Boolean(cfg?.prefer_repeater_outbound)}
                  disabled={op.busy}
                  onChange={(e) =>
                    void updateConfig(
                      { prefer_repeater_outbound: e.currentTarget.checked },
                      "养猫中继出站偏好已保存",
                    )
                  }
                />
              </Stack>
            </SimpleGrid>
          </Stack>
        </Panel>

        {/* 4. 核心、配置、规则库与日志 */}
        <Panel title="核心与配置" icon={Settings2}>
          <Tabs value={activeTab} onChange={(v) => setActiveTab(v || "config")}>
            <Tabs.List
              mb="md"
              style={{ flexWrap: "nowrap", overflowX: "auto", overflowY: "hidden" }}
            >
              <Tabs.Tab
                value="config"
                leftSection={<FileCode2 size={14} />}
                style={{ flexShrink: 0 }}
              >
                订阅与配置
              </Tabs.Tab>
              <Tabs.Tab
                value="core"
                leftSection={<ShieldCheck size={14} />}
                style={{ flexShrink: 0 }}
              >
                核心程序
              </Tabs.Tab>
              <Tabs.Tab
                value="data"
                leftSection={<Database size={14} />}
                style={{ flexShrink: 0 }}
              >
                规则数据库
              </Tabs.Tab>
              <Tabs.Tab
                value="logs"
                leftSection={<ScrollText size={14} />}
                style={{ flexShrink: 0 }}
              >
                运行日志
              </Tabs.Tab>
            </Tabs.List>

            {/* Tab 1: 订阅与 YAML 配置 */}
            <Tabs.Panel value="config">
              <Stack gap="md">
                <Alert variant="light" color="blue" py="xs">
                  <Text size="xs">
                    导入订阅或上传 YAML 配置后，启动时会自动适配本地监听端口。
                  </Text>
                </Alert>

                <TextInput
                  size="xs"
                  label="配置订阅链接（HTTP/HTTPS）"
                  placeholder="https://example.com/sub?..."
                  value={subUrl}
                  onChange={(e) => setSubUrl(e.currentTarget.value)}
                />
                <SimpleGrid cols={{ base: 1, sm: 2 }} spacing="sm">
                  <TextInput
                    size="xs"
                    label="配置名称（可选）"
                    placeholder="如：主力订阅"
                    value={subName}
                    onChange={(e) => setSubName(e.currentTarget.value)}
                  />
                  <TextInput
                    size="xs"
                    label="自定义 User-Agent（可选）"
                    placeholder="留空使用默认"
                    value={subUa}
                    onChange={(e) => setSubUa(e.currentTarget.value)}
                  />
                </SimpleGrid>

                <Group gap="xs" wrap="wrap">
                  <Button
                    size="xs"
                    leftSection={<Download size={14} />}
                    loading={op.busy}
                    onClick={() => void handleFetchSubscription()}
                  >
                    拉取 / 更新订阅
                  </Button>
                  <Button
                    size="xs"
                    variant="light"
                    leftSection={<Upload size={14} />}
                    disabled={op.busy}
                    onClick={() => yamlInputRef.current?.click()}
                  >
                    上传本地 YAML
                  </Button>
                  <Button
                    size="xs"
                    variant="light"
                    leftSection={<Download size={14} />}
                    loading={yamlDownloading}
                    disabled={op.busy || !data?.yaml?.installed}
                    onClick={() => void handleDownloadYaml()}
                  >
                    下载当前 YAML
                  </Button>
                  <Button
                    size="xs"
                    variant="light"
                    leftSection={<FileCode2 size={14} />}
                    disabled={op.busy}
                    onClick={() => void openYamlEditor()}
                  >
                    编辑配置文件
                  </Button>
                  <input
                    ref={yamlInputRef}
                    type="file"
                    accept=".yaml,.yml,.txt"
                    style={{ display: "none" }}
                    onChange={(e) => {
                      const file = e.currentTarget.files?.[0];
                      e.currentTarget.value = "";
                      void handleUploadYaml(file);
                    }}
                  />
                </Group>

                {data?.yaml?.installed && (
                  <Text size="xs" c="dimmed">
                    当前配置体积：{formatSize(data.yaml.bytes)}
                    {cfg?.subscription_updated_at
                      ? ` · 最近拉取：${new Date(cfg.subscription_updated_at * 1000).toLocaleString()}`
                      : ""}
                  </Text>
                )}
              </Stack>
            </Tabs.Panel>

            {/* Tab 2: 核心二进制 */}
            <Tabs.Panel value="core">
              <Stack gap="md">
                {dl?.kind === "core" && renderDownloadBanner()}
                <InfoGrid
                  items={[
                    [
                      "安装状态",
                      data?.core?.installed ? "已安装" : "未安装",
                    ],
                    ["核心版本", data?.core?.version || "—"],
                    ["占用空间", data?.core?.installed ? formatSize(data.core.bytes) : "—"],
                    [
                      "剩余空间",
                      data?.cache_free_bytes ? formatSize(data.cache_free_bytes) : "—",
                    ],
                  ]}
                />

                {/* 预置核心一键下载 */}
                <Box
                  p="sm"
                  style={{
                    borderRadius: "var(--mantine-radius-md)",
                    border: "1px solid var(--zwrt-card-border, rgba(128,128,128,0.22))",
                  }}
                >
                  <Stack gap="sm">
                    <Group justify="space-between" align="center" wrap="wrap" gap="xs">
                      <Text size="sm" fw={600}>
                        预置核心源（一键下载安装）
                      </Text>
                      <Select
                        size="xs"
                        allowDeselect={false}
                        value={mirror}
                        disabled={op.busy}
                        onChange={(v) => v && setMirror(v)}
                        style={{ flex: "1 1 180px", maxWidth: 240 }}
                        data={(data?.presets?.mirrors || []).map((m) => ({
                          value: m.id,
                          label: m.label,
                        }))}
                      />
                    </Group>
                    <SimpleGrid cols={{ base: 1, sm: 2 }} spacing="xs">
                      {(data?.presets?.cores || []).map((preset) => (
                        <Box
                          key={preset.id}
                          p="xs"
                          style={{
                            borderRadius: "var(--mantine-radius-sm)",
                            border: "1px solid var(--zwrt-card-border, rgba(128,128,128,0.18))",
                          }}
                        >
                          <Stack gap={6}>
                            <Group justify="space-between" wrap="nowrap" gap="xs">
                              <Text size="xs" fw={600}>
                                {preset.label}
                              </Text>
                              <Badge size="xs" variant="light" color="blue">
                                {preset.size_hint}
                              </Badge>
                            </Group>
                            <Text size="xs" c="dimmed">
                              {preset.desc}
                            </Text>
                            <Group gap="xs" wrap="wrap">
                              <Button
                                size="xs"
                                style={{ flex: "1 1 120px" }}
                                variant={preset.id === "stable_armv7" ? "filled" : "light"}
                                leftSection={<Download size={14} />}
                                loading={installingPreset === preset.id}
                                disabled={dlActive || (op.busy && installingPreset !== preset.id)}
                                onClick={() =>
                                  void handleInstallCorePreset(preset.id, preset.label)
                                }
                              >
                                {data?.core?.installed ? "下载覆盖更新" : "一键下载安装"}
                              </Button>
                              <Tooltip label="用当前浏览器直接下载到本地，再手动上传">
                                <Button
                                  size="xs"
                                  variant="default"
                                  leftSection={<ExternalLink size={13} />}
                                  loading={resolvingManual === `core:${preset.id}`}
                                  disabled={Boolean(resolvingManual)}
                                  onClick={() =>
                                    void handleManualDownloadPreset("core", preset.id)
                                  }
                                >
                                  手动下载
                                </Button>
                              </Tooltip>
                            </Group>
                          </Stack>
                        </Box>
                      ))}
                    </SimpleGrid>
                  </Stack>
                </Box>

                <Text size="xs" c="dimmed">
                  也支持手动上传 <strong>Linux ARMv7</strong> 可执行文件、<code>.gz</code> 或 <code>.tar.gz</code> 压缩包。
                </Text>

                <Group gap="xs" wrap="wrap">
                  <Button
                    variant="light"
                    leftSection={<Upload size={15} />}
                    loading={op.busy && !installingPreset}
                    disabled={Boolean(installingPreset)}
                    onClick={() => coreInputRef.current?.click()}
                  >
                    上传本地 ARMv7 核心
                  </Button>
                  {data?.core?.installed && (
                    <Button
                      color="red"
                      variant="light"
                      leftSection={<Trash2 size={15} />}
                      loading={op.busy && !installingPreset}
                      disabled={Boolean(installingPreset)}
                      onClick={() => void handleRemoveCore()}
                    >
                      卸载核心
                    </Button>
                  )}
                  <input
                    ref={coreInputRef}
                    type="file"
                    style={{ display: "none" }}
                    onChange={(e) => {
                      const file = e.currentTarget.files?.[0];
                      e.currentTarget.value = "";
                      void handleUploadCore(file);
                    }}
                  />
                </Group>

                <Group align="flex-end" gap="xs" wrap="wrap">
                  <TextInput
                    label="或从自定义 HTTPS 链接下载核心"
                    placeholder="https://.../core-linux-armv7.gz"
                    value={coreUrl}
                    onChange={(e) => setCoreUrl(e.currentTarget.value)}
                    style={{ flex: "1 1 260px" }}
                  />
                  <Button
                    variant="light"
                    leftSection={<Download size={15} />}
                    loading={op.busy && !installingPreset}
                    disabled={Boolean(installingPreset)}
                    onClick={() => void handleFetchCore()}
                  >
                    下载并安装
                  </Button>
                </Group>
              </Stack>
            </Tabs.Panel>

            {/* Tab 3: 规则数据库（GeoIP / GeoSite / MMDB） */}
            <Tabs.Panel value="data">
              <Stack gap="md">
                {dl?.kind === "data" && renderDownloadBanner()}
                <Box
                  p="sm"
                  style={{
                    borderRadius: "var(--mantine-radius-md)",
                    border: "1px solid var(--zwrt-card-border, rgba(128,128,128,0.22))",
                  }}
                >
                  <Stack gap="sm">
                    <Group justify="space-between" align="center" wrap="wrap" gap="xs">
                      <Stack gap={2}>
                        <Text size="sm" fw={600}>
                          预置规则数据库（一键下载）
                        </Text>
                        <Text size="xs" c="dimmed">
                          推荐安装精简三件套（共约 780 KB），轻巧省空间；也可按需单独下载完整版。
                        </Text>
                      </Stack>
                      <Group gap="xs" wrap="wrap" style={{ width: "100%" }}>
                        <Select
                          size="xs"
                          allowDeselect={false}
                          value={mirror}
                          disabled={op.busy}
                          onChange={(v) => v && setMirror(v)}
                          style={{ flex: "1 1 180px", maxWidth: 230 }}
                          data={(data?.presets?.mirrors || []).map((m) => ({
                            value: m.id,
                            label: m.label,
                          }))}
                        />
                        <Button
                          size="xs"
                          leftSection={<Download size={14} />}
                          loading={installingPreset === "lite_pack"}
                          disabled={dlActive || (op.busy && installingPreset !== "lite_pack")}
                          onClick={() => void handleInstallLitePack()}
                        >
                          一键安装精简三件套
                        </Button>
                      </Group>
                    </Group>

                    <SimpleGrid cols={{ base: 1, sm: 2 }} spacing="xs">
                      {(data?.presets?.data_files || []).map((item) => {
                        const existing = (data?.data_files || []).find(
                          (f) => f.name.toLowerCase() === item.filename.toLowerCase(),
                        );
                        return (
                          <Group
                            key={item.id}
                            justify="space-between"
                            wrap="nowrap"
                            p="xs"
                            style={{
                              borderRadius: "var(--mantine-radius-sm)",
                              border: "1px solid var(--zwrt-card-border, rgba(128,128,128,0.16))",
                            }}
                          >
                            <Stack gap={2} style={{ minWidth: 0, flex: 1 }}>
                              <Group gap={6} wrap="nowrap">
                                <Text size="xs" fw={600} truncate>
                                  {item.label}
                                </Text>
                                <Badge
                                  size="xs"
                                  variant="light"
                                  color={item.lite ? "teal" : "gray"}
                                  style={{ flexShrink: 0 }}
                                >
                                  {item.size_hint}
                                </Badge>
                              </Group>
                              <Text size="xs" c="dimmed" ff="monospace" truncate>
                                {item.filename}
                                {existing ? ` · 本地 ${formatSize(existing.bytes)}` : ""}
                              </Text>
                            </Stack>
                            <Group gap={4} wrap="nowrap" style={{ flexShrink: 0 }}>
                              <Button
                                size="compact-xs"
                                variant="light"
                                loading={installingPreset === item.id}
                                disabled={dlActive || (op.busy && installingPreset !== item.id)}
                                onClick={() =>
                                  void handleInstallDataPreset(item.id, item.label)
                                }
                              >
                                {existing ? "更新" : "下载"}
                              </Button>
                              <Tooltip label="浏览器手动下载">
                                <ActionIcon
                                  size="sm"
                                  variant="subtle"
                                  loading={resolvingManual === `data:${item.id}`}
                                  disabled={Boolean(resolvingManual)}
                                  onClick={() =>
                                    void handleManualDownloadPreset("data", item.id)
                                  }
                                >
                                  <ExternalLink size={13} />
                                </ActionIcon>
                              </Tooltip>
                            </Group>
                          </Group>
                        );
                      })}
                    </SimpleGrid>
                  </Stack>
                </Box>

                <Group gap="xs" wrap="wrap">
                  <Button
                    size="xs"
                    variant="light"
                    leftSection={<Upload size={14} />}
                    loading={op.busy && !installingPreset}
                    disabled={Boolean(installingPreset)}
                    onClick={() => dataInputRef.current?.click()}
                  >
                    上传本地数据文件
                  </Button>
                  <input
                    ref={dataInputRef}
                    type="file"
                    style={{ display: "none" }}
                    onChange={(e) => {
                      const file = e.currentTarget.files?.[0];
                      e.currentTarget.value = "";
                      void handleUploadDataFile(file);
                    }}
                  />
                </Group>

                <Group align="flex-end" gap="xs" wrap="wrap">
                  <TextInput
                    size="xs"
                    label="保存文件名"
                    placeholder="Country.mmdb"
                    value={dataName}
                    onChange={(e) => setDataName(e.currentTarget.value)}
                    style={{ flex: "0 1 170px" }}
                  />
                  <TextInput
                    size="xs"
                    label="自定义 HTTPS 下载地址"
                    placeholder="https://.../Country.mmdb"
                    value={dataUrl}
                    onChange={(e) => setDataUrl(e.currentTarget.value)}
                    style={{ flex: "1 1 240px" }}
                  />
                  <Button
                    size="xs"
                    variant="light"
                    leftSection={<Download size={14} />}
                    loading={op.busy && !installingPreset}
                    disabled={Boolean(installingPreset)}
                    onClick={() => void handleFetchDataFile()}
                  >
                    下载保存
                  </Button>
                </Group>

                {Array.isArray(data?.data_files) && data.data_files.length > 0 ? (
                  <Table.ScrollContainer minWidth={380}>
                    <Table striped highlightOnHover verticalSpacing="xs" fz="xs">
                      <Table.Thead>
                        <Table.Tr>
                          <Table.Th>已安装数据文件</Table.Th>
                          <Table.Th>体积</Table.Th>
                          <Table.Th ta="right">操作</Table.Th>
                        </Table.Tr>
                      </Table.Thead>
                      <Table.Tbody>
                        {data.data_files.map((f) => (
                          <Table.Tr key={f.name}>
                            <Table.Td ff="monospace">{f.name}</Table.Td>
                            <Table.Td>{formatSize(f.bytes)}</Table.Td>
                            <Table.Td ta="right">
                              <ActionIcon
                                color="red"
                                variant="subtle"
                                size="sm"
                                disabled={op.busy}
                                onClick={() => void handleDeleteDataFile(f.name)}
                              >
                                <Trash2 size={14} />
                              </ActionIcon>
                            </Table.Td>
                          </Table.Tr>
                        ))}
                      </Table.Tbody>
                    </Table>
                  </Table.ScrollContainer>
                ) : (
                  <Text size="xs" c="dimmed">
                    尚未安装任何规则数据库文件，可点击上方「一键安装精简三件套」。
                  </Text>
                )}
              </Stack>
            </Tabs.Panel>

            {/* Tab 4: 实时日志 */}
            <Tabs.Panel value="logs">
              <Stack gap="sm">
                <Group justify="space-between">
                  <Text size="xs" c="dimmed">
                    最近 150 行运行日志
                  </Text>
                  <Button
                    size="xs"
                    variant="light"
                    leftSection={<RefreshCw size={14} />}
                    loading={logsLoading}
                    onClick={() => void loadLogs()}
                  >
                    刷新日志
                  </Button>
                </Group>
                <Code
                  block
                  style={{
                    maxHeight: 340,
                    overflow: "auto",
                    fontSize: 11,
                    whiteSpace: "pre-wrap",
                    wordBreak: "break-all",
                  }}
                >
                  {logs.length > 0 ? logs.join("\n") : "暂无运行日志。"}
                </Code>
              </Stack>
            </Tabs.Panel>
          </Tabs>
        </Panel>
      </LoadState>

      {/* 弹出式 YAML 配置编辑器 */}
      <Modal
        opened={yamlModalOpen}
        onClose={() => !op.busy && setYamlModalOpen(false)}
        title={
          <Group gap="xs">
            <Text fw={600} size="sm">
              编辑配置文件（YAML）
            </Text>
            {!yamlLoading && yamlDraft && (
              <Badge size="xs" variant="light" color="gray">
                {yamlDraft.split("\n").length} 行 · {formatSize(yamlDraft.length)}
              </Badge>
            )}
            {!yamlLoading && yamlDraft !== yamlSaved && (
              <Badge size="xs" color="orange" variant="light">
                未保存
              </Badge>
            )}
          </Group>
        }
        size="xl"
      >
        <Stack gap="sm">
          {yamlLoading ? (
            <Stack
              align="center"
              justify="center"
              gap="sm"
              style={{
                height: "min(58vh, 500px)",
                borderRadius: "var(--mantine-radius-md)",
                border: "1px solid var(--zwrt-card-border, rgba(128,128,128,0.28))",
                background: "#111622",
              }}
            >
              <Loader size="md" />
              <Text size="sm" c="dimmed">
                正在读取配置文件
                {data?.yaml?.bytes ? `（${formatSize(data.yaml.bytes)}）` : ""}…
              </Text>
            </Stack>
          ) : (
            <YamlCodeEditor
              value={yamlDraft}
              onChange={setYamlDraft}
              disabled={op.busy}
              height="min(58vh, 500px)"
              placeholder="在此粘贴或编辑 YAML 配置（包含 proxies / proxy-groups / rules）…"
            />
          )}
          <Group justify="space-between" gap="xs" wrap="wrap">
            <Group gap="xs">
              <Button
                size="xs"
                variant="subtle"
                leftSection={<RefreshCw size={13} />}
                loading={yamlLoading}
                disabled={op.busy}
                onClick={() => void loadYamlContent()}
              >
                重新加载
              </Button>
              <Button
                size="xs"
                variant="subtle"
                leftSection={<Download size={13} />}
                loading={yamlDownloading}
                disabled={op.busy || yamlLoading || !yamlDraft}
                onClick={() => void handleDownloadYaml(yamlDraft)}
              >
                下载 YAML
              </Button>
            </Group>
            <Group gap="xs">
              <Button
                variant="subtle"
                disabled={op.busy}
                onClick={() => setYamlModalOpen(false)}
              >
                取消
              </Button>
              <Button
                loading={op.busy}
                disabled={yamlLoading || !yamlDraft.trim()}
                onClick={() => void saveYamlDraft()}
              >
                保存并应用
              </Button>
            </Group>
          </Group>
        </Stack>
      </Modal>
    </Stack>
  );
}
