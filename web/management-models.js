import { integer } from "./datad-models.js";
const controls = /[\x00-\x1f\x7f-\x9f]/;
export const lines = (text) =>
  String(text ?? "")
    .split(/\r?\n/)
    .map((x) => x.trim())
    .filter(Boolean);
export const bytes = (text) => new TextEncoder().encode(text).length;
export function secureUrl(raw, schemes = ["https:"], origin = false) {
  if (!raw) return;
  let url;
  try {
    url = new URL(raw);
  } catch {
    throw new Error("地址格式无效");
  }
  if (
    !schemes.includes(url.protocol) ||
    !url.hostname ||
    url.username ||
    url.password ||
    url.hash ||
    (origin && (url.search || !["", "/"].includes(url.pathname)))
  )
    throw new Error("地址协议、凭据或路径不符合要求");
}
const templateControls = /[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/;
export function isJsonContentType(ct = "") {
  const media = String(ct ?? "").split(";")[0].trim().toLowerCase();
  return !media || media === "application/json" || media.endsWith("+json");
}
export function isFormContentType(ct = "") {
  return (
    String(ct ?? "").split(";")[0].trim().toLowerCase() ===
    "application/x-www-form-urlencoded"
  );
}
export function renderWebhookTemplatePreview(
  template,
  contentType = "",
  sample = {},
) {
  const vars = {
    from: sample.from ?? "10086",
    text: sample.text ?? '验证码 "123456"\n请勿泄露',
    date: sample.date ?? "2026-12-06 20:00:00",
    kind: sample.kind ?? "sms",
    title: sample.title ?? "新短信来自 10086",
    content: sample.content ?? '短信来自 10086\n验证码 "123456"\n请勿泄露',
    device_info:
      sample.device_info ?? "设备信息\n设备名称: U50 Pro\n电池电量: 80%",
    nickname: sample.nickname ?? "U50 Pro",
  };
  const jsonMode = isJsonContentType(contentType);
  const formMode = isFormContentType(contentType);
  const encode = (raw) => {
    const s = String(raw ?? "");
    if (jsonMode) return JSON.stringify(s).slice(1, -1);
    if (formMode) return encodeURIComponent(s).replace(/%20/g, "+");
    return s;
  };
  return String(template ?? "").replace(
    /\{\{\s*(from|text|date|kind|title|content|device_info|nickname)\s*\}\}/g,
    (_, key) => encode(vars[key]),
  );
}
export function forwardPatch(
  config,
  original,
  {
    smtpPassword = "",
    secret = "",
    clearSmtp = false,
    clearSecret = false,
  } = {},
) {
  if (!["smtp", "webhook", "dingtalk", "wecom", "sms"].includes(config.method))
    throw new Error("请选择转发方式");
  if (
    bytes(config.nickname ?? "") > 255 ||
    controls.test(config.nickname ?? "")
  )
    throw new Error("备注过长或包含控制字符");
  const webhookUrl = String(config.webhook_url ?? "").trim();
  const dingtalkWebhook = String(config.dingtalk_webhook ?? "").trim();
  const wecomWebhook = String(config.wecom_webhook ?? "").trim();
  const webhookContentType = String(config.webhook_content_type ?? "").trim();
  const webhookTemplate = String(config.webhook_body_template ?? "");
  secureUrl(webhookUrl);
  secureUrl(dingtalkWebhook);
  secureUrl(wecomWebhook);
  if (dingtalkWebhook) {
    const u = new URL(dingtalkWebhook);
    if (u.hostname !== "oapi.dingtalk.com" || u.pathname !== "/robot/send")
      throw new Error(
        "钉钉机器人地址须为 https://oapi.dingtalk.com/robot/send?access_token=...",
      );
  }
  if (wecomWebhook) {
    const u = new URL(wecomWebhook);
    if (
      u.hostname !== "qyapi.weixin.qq.com" ||
      u.pathname !== "/cgi-bin/webhook/send" ||
      !u.searchParams.get("key")?.trim()
    )
      throw new Error(
        "企业微信机器人地址须为 https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=...",
      );
  }
  if (
    webhookContentType &&
    (bytes(webhookContentType) > 128 ||
      controls.test(webhookContentType) ||
      !webhookContentType.includes("/"))
  )
    throw new Error("Content-Type 格式无效");
  if (webhookTemplate) {
    if (
      bytes(webhookTemplate) > 4096 ||
      templateControls.test(webhookTemplate)
    )
      throw new Error("自定义请求体模板不能超过 4096 字节且不能包含异常控制字符");
    if (isJsonContentType(webhookContentType)) {
      try {
        JSON.parse(
          renderWebhookTemplatePreview(webhookTemplate, webhookContentType),
        );
      } catch {
        throw new Error("JSON 模板格式无效，请检查引号、逗号和括号");
      }
    }
  }
  function phones(values, max) {
    if (
      values.length > max ||
      values.some((v) => !/^\+?\d{3,32}$/.test(v) || v.length > 32) ||
      new Set(values.map((v) => v.replace(/^\+/, ""))).size !== values.length
    )
      throw new Error(`号码无效、重复或超过 ${max} 个`);
  }
  phones(config.sms_to_phone ?? [], 3);
  phones(config.blacklist_phone ?? [], 64);
  const keywords = config.blacklist_keywords ?? [];
  if (
    keywords.length > 32 ||
    new Set(keywords).size !== keywords.length ||
    keywords.some((v) => !v.trim() || bytes(v) > 128 || controls.test(v))
  )
    throw new Error("关键词最多 32 个，每项不超过 128 字节且不能重复");
  if (
    smtpPassword.length > 512 ||
    controls.test(smtpPassword) ||
    bytes(secret) > 256 ||
    controls.test(secret)
  )
    throw new Error("渠道凭据格式无效");
  const s = config.smtp ?? {},
    smtpPresent = !clearSmtp && (s.host || s.username || s.to || smtpPassword);
  if (
    smtpPresent &&
    (!s.host?.includes(".") ||
      s.host.includes("/") ||
      ![465, 587].includes(Number(s.port)) ||
      !s.username?.includes("@") ||
      !s.to?.includes("@") ||
      !(s.password_configured || smtpPassword))
  )
    throw new Error("SMTP 须填写服务器域名、465/587 端口、完整邮箱和授权码");
  if (
    config.enabled &&
    !{
      smtp: smtpPresent,
      webhook: !!webhookUrl,
      dingtalk: !!dingtalkWebhook,
      wecom: !!wecomWebhook,
      sms: !!config.sms_to_phone?.length,
    }[config.method]
  )
    throw new Error("请先配置当前转发渠道");
  const normalized = {
    ...config,
    webhook_url: webhookUrl,
    webhook_body_template: webhookTemplate,
    webhook_content_type: webhookContentType,
    dingtalk_webhook: dingtalkWebhook,
    wecom_webhook: wecomWebhook,
  };
  const strKeys = new Set([
    "webhook_url",
    "webhook_body_template",
    "webhook_content_type",
    "dingtalk_webhook",
    "wecom_webhook",
    "nickname",
  ]);
  const patch = { enabled: !!config.enabled, method: config.method };
  for (const k of [
    "webhook_url",
    "webhook_body_template",
    "webhook_content_type",
    "webhook_forward_device_info",
    "dingtalk_webhook",
    "wecom_webhook",
    "wecom_forward_device_info",
    "sms_to_phone",
    "power_forward_enabled",
    "blacklist_phone",
    "blacklist_keywords",
    "nickname",
    "smtp_forward_device_info",
    "dingtalk_forward_device_info",
    "sms_forward_device_info",
  ]) {
    const nextVal = strKeys.has(k) ? (normalized[k] ?? "") : normalized[k];
    const origVal = strKeys.has(k) ? (original[k] ?? "") : original[k];
    if (JSON.stringify(nextVal) !== JSON.stringify(origVal))
      patch[k] = nextVal;
  }
  if (clearSecret || secret)
    patch.dingtalk_secret = clearSecret ? "" : secret.trim();
  if (
    clearSmtp ||
    JSON.stringify(s) !== JSON.stringify(original.smtp) ||
    smtpPassword
  ) {
    patch.smtp = clearSmtp
      ? { host: "", port: 0, username: "", to: "", password: "" }
      : { host: s.host, port: Number(s.port), username: s.username, to: s.to };
    if (!clearSmtp && smtpPassword) patch.smtp.password = smtpPassword;
  }
  return patch;
}
export function nmsEnrollment(input) {
  try {
    if (!input.trim() || input.length > 16384) throw Error();
    const raw = input.replace(/\s/g, "").replace(/-/g, "+").replace(/_/g, "/");
    if (!/^[A-Za-z0-9+/]+={0,2}$/.test(raw)) throw Error();
    const data = Uint8Array.from(atob(raw), (c) => c.charCodeAt(0));
    if (data.length > 8192) throw Error();
    const obj = JSON.parse(
      new TextDecoder("utf-8", { fatal: true }).decode(data),
    );
    if (
      !/^enr_[0-9a-f]{32}$/.test(obj.username) ||
      typeof obj.password !== "string" ||
      !obj.password.trim() ||
      obj.password.length > 4096 ||
      controls.test(obj.password)
    )
      throw Error();
    return { username: obj.username, password: obj.password };
  } catch {
    throw new Error("接入码格式无效，请完整复制 NMS 提供的 Base64 接入码");
  }
}
export function validateWebServices(services) {
  if (
    services.length > 8 ||
    new Set(services.map((v) => Number(v.port))).size !== services.length
  )
    throw new Error("后台最多 8 个，端口不能重复");
  for (const s of services.filter((v) => v.kind === "web")) {
    if (!s.name?.trim() || bytes(s.name) > 80 || controls.test(s.name))
      throw new Error("后台名称无效");
    integer(s.port, 1, 65535, "后台端口");
    if ([9460, 9461].includes(Number(s.port)))
      throw new Error("不能使用 9460/9461 端口");
  }
}
export function nmsPayload(
  config,
  { password = "", clearPassword = false, passwordConfigured = false } = {},
) {
  const interval = integer(
    config.report_interval_seconds,
    10,
    3600,
    "上报间隔",
  );
  secureUrl(config.broker, ["wss:", "ssl:"]);
  secureUrl(config.platform_url, ["https:"], true);
  if (config.remote_origins.length > 4) throw new Error("备用地址最多 4 个");
  config.remote_origins.forEach((v) => secureUrl(v, ["https:"], true));
  const services = config.services ?? [];
  validateWebServices(services);
  if (config.enabled) {
    if (
      !config.broker ||
      !config.username ||
      !(password || passwordConfigured) ||
      clearPassword
    )
      throw new Error("启用前请填写 MQTT 地址、用户名和密码");
    for (const k of ["vendor", "model", "identity"])
      if (!config[k] || /[\s/+#]/.test(config[k]))
        throw new Error("请填写有效的厂商、型号和设备标识");
    if (config.remote_enabled && !config.platform_url)
      throw new Error("远程访问需要平台地址");
  }
  return Object.fromEntries([
    ...[
      "enabled",
      "broker",
      "platform_url",
      "remote_origins",
      "username",
      "ca_pem",
      "vendor",
      "model",
      "identity_type",
      "identity",
      "platform",
      "remote_enabled",
      "remote_panel_control_enabled",
    ].map((k) => [k, config[k]]),
    ["report_interval_seconds", interval],
    ["password", password],
    ["clear_password", clearPassword],
    [
      "web_services",
      services
        .filter((v) => v.kind === "web")
        .map((v) => ({ name: v.name, port: Number(v.port), kind: "web" })),
    ],
  ]);
}
