import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Alert,
  Badge,
  Button,
  Code,
  Group,
  PasswordInput,
  Select,
  SimpleGrid,
  Stack,
  Switch,
  Text,
  Textarea,
  TextInput,
} from "@mantine/core";
import { Mail, MessageSquare } from "lucide-react";
import {
  forwardPatch,
  isJsonContentType,
  lines,
  renderWebhookTemplatePreview,
} from "../management-models.js";
import { changed } from "../settings-models.js";
import { REASONS } from "../automation-models.js";
import {
  useDirtyGuard,
  useOperation,
  usePageApi,
  useResource,
} from "./hooks.jsx";
import { LoadState, RefreshButton } from "./forms.jsx";
import { Panel, useServices } from "./ui.jsx";
const WEBHOOK_PRESETS = [
  {
    label: "默认 JSON",
    ct: "",
    body: "",
  },
  {
    label: "飞书机器人",
    ct: "application/json",
    body: '{\n  "msg_type": "text",\n  "content": {\n    "text": "{{content}}"\n  }\n}',
  },
  {
    label: "企微 / 钉钉格式",
    ct: "application/json",
    body: '{\n  "msgtype": "text",\n  "text": {\n    "content": "{{content}}"\n  }\n}',
  },
  {
    label: "Bark",
    ct: "application/json",
    body: '{\n  "title": "{{title}}",\n  "body": "{{text}}"\n}',
  },
  {
    label: "PushPlus",
    ct: "application/json",
    body: '{\n  "token": "替换为你的Token",\n  "title": "{{title}}",\n  "content": "{{content}}"\n}',
  },
  {
    label: "纯文本 (ntfy)",
    ct: "text/plain; charset=utf-8",
    body: "{{content}}",
  },
];
const WEBHOOK_VARS = [
  { key: "{{from}}", desc: "发件人" },
  { key: "{{text}}", desc: "正文" },
  { key: "{{date}}", desc: "时间" },
  { key: "{{title}}", desc: "标题" },
  { key: "{{content}}", desc: "完整排版" },
  { key: "{{kind}}", desc: "类型" },
  { key: "{{device_info}}", desc: "设备信息" },
  { key: "{{nickname}}", desc: "设备备注" },
];
const defaults = {
  enabled: false,
  method: "webhook",
  webhook_url: "",
  webhook_body_template: "",
  webhook_content_type: "",
  webhook_forward_device_info: false,
  dingtalk_webhook: "",
  dingtalk_secret_configured: false,
  wecom_webhook: "",
  wecom_forward_device_info: false,
  sms_to_phone: [],
  smtp: {
    host: "",
    port: 465,
    username: "",
    to: "",
    password_configured: false,
  },
  power_forward_enabled: false,
  blacklist_phone: [],
  blacklist_keywords: [],
  nickname: "",
  smtp_forward_device_info: false,
  dingtalk_forward_device_info: false,
  sms_forward_device_info: false,
};
export function ForwardPage() {
  const api = usePageApi(),
    { ask } = useServices(),
    op = useOperation(),
    resource = useResource(() => api.request("/sms/forward/config")),
    [form, setForm] = useState(null),
    [initial, setInitial] = useState(null),
    status = useResource(() => api.request("/sms/forward/status"), [], 5000),
    tplRef = useRef(null);
  useEffect(() => {
    if (resource.data) {
      const c = {
          ...defaults,
          ...resource.data.config,
          smtp: { ...defaults.smtp, ...resource.data.config?.smtp },
        },
        f = {
          config: c,
          smtpPassword: "",
          secret: "",
          clearSmtp: false,
          clearSecret: false,
          phones: c.sms_to_phone.join("\n"),
          blocked: c.blacklist_phone.join("\n"),
          keywords: c.blacklist_keywords.join("\n"),
        };
      setForm(f);
      setInitial(f);
      if (resource.data.status) status.setData(resource.data.status);
    }
  }, [resource.data]);
  const dirty = !!form && changed(form, initial);
  useDirtyGuard(dirty);
  const c = form?.config,
    current = status.data ?? resource.data?.status;
  function set(key, value) {
    setForm((f) => ({ ...f, config: { ...f.config, [key]: value } }));
  }
  function insertVar(token) {
    const el = tplRef.current;
    const cur = c?.webhook_body_template ?? "";
    if (el && typeof el.selectionStart === "number") {
      const start = el.selectionStart;
      const end = el.selectionEnd ?? start;
      const next = cur.slice(0, start) + token + cur.slice(end);
      set("webhook_body_template", next);
      requestAnimationFrame(() => {
        el.focus();
        el.setSelectionRange(start + token.length, start + token.length);
      });
    } else {
      set("webhook_body_template", cur + token);
    }
  }
  const tplPreview = useMemo(() => {
    if (!c || c.method !== "webhook") return null;
    const tpl = c.webhook_body_template ?? "";
    const ct = c.webhook_content_type || "application/json";
    if (!tpl.trim()) {
      const def = {
        from: "10086",
        text: '验证码 "123456"\n请勿泄露',
        date: "2026-12-06 20:00:00",
      };
      if (c.webhook_forward_device_info)
        def.device_info = "设备信息\n设备名称: U50 Pro\n电池电量: 80%";
      return { ok: true, text: JSON.stringify(def, null, 2) };
    }
    const rendered = renderWebhookTemplatePreview(tpl, ct, {
      nickname: c.nickname || "U50 Pro",
      content: c.webhook_forward_device_info
        ? '短信来自 10086\n验证码 "123456"\n请勿泄露\n\n设备信息\n设备名称: U50 Pro\n电池电量: 80%'
        : '短信来自 10086\n验证码 "123456"\n请勿泄露',
    });
    if (isJsonContentType(ct)) {
      try {
        return {
          ok: true,
          text: JSON.stringify(JSON.parse(rendered), null, 2),
        };
      } catch (e) {
        return { ok: false, text: rendered, error: e.message };
      }
    }
    return { ok: true, text: rendered };
  }, [
    c?.method,
    c?.webhook_body_template,
    c?.webhook_content_type,
    c?.webhook_forward_device_info,
    c?.nickname,
  ]);
  const field = (key, label, props = {}) => (
    <TextInput
      label={label}
      value={c?.[key] ?? ""}
      disabled={op.busy}
      onChange={(e) => set(key, e.target.value)}
      {...props}
    />
  );
  async function save() {
    await op.run(
      async () => {
        const nextConfig = {
            ...c,
            sms_to_phone: lines(form.phones),
            blacklist_phone: lines(form.blocked),
            blacklist_keywords: lines(form.keywords),
          },
          payload = forwardPatch(nextConfig, initial.config, form);
        const result = await api.request("/sms/forward/config", {
          method: "POST",
          body: payload,
          timeout: 60000,
        });
        if (typeof result.enabled !== "boolean")
          throw new Error("设备未确认保存结果");
        status.setData(result);
        const saved = await api.request("/sms/forward/config");
        resource.setData(saved);
        return true;
      },
      { write: true, message: "转发配置已保存并重新读取" },
    );
  }
  async function test() {
    if (dirty) {
      op.clear();
      return;
    }
    if (
      !(await ask({
        title: "发送测试消息？",
        body: (
          <Text size="sm">
            向当前已保存渠道发送固定测试消息。短信渠道可能产生费用。
          </Text>
        ),
        confirm: "发送",
      }))
    )
      return;
    await op.run(
      async () => {
        let result;
        try {
          result = await api.request("/sms/forward/test", {
            method: "POST",
            body: {},
            timeout: 60000,
          });
        } catch (e) {
          void status.refresh();
          throw new Error(REASONS[e.message] || e.message);
        }
        status.setData(result);
        if (result.last_result !== "sent")
          throw new Error(
            REASONS[result.last_result] ||
              `投递未确认（${result.last_result ?? "未知"}）`,
          );
        return result;
      },
      { write: true, message: "测试消息发送成功" },
    );
  }
  return (
    <Stack>
      <LoadState resource={resource}>
        {c && (
          <>
            <Panel
              title="短信转发"
              icon={MessageSquare}
              right={
                <Group>
                  <Badge size="xs" color={current?.enabled ? "green" : "gray"}>
                    {current?.enabled ? "已开启" : "未开启"}
                  </Badge>
                  <RefreshButton
                    resource={resource}
                    disabled={op.busy || dirty}
                  />
                </Group>
              }
            >
              <Stack>
                {status.error && (
                  <Alert color="orange">{status.error} · 下方为上次状态</Alert>
                )}
                <Text size="xs" c="dimmed">
                  最近投递：
                  {REASONS[current?.last_result] ||
                    current?.last_result ||
                    "暂无投递"}
                </Text>
                {current?.power_forward_enabled && (
                  <Text size="xs" c="dimmed">
                    电源通知：
                    {REASONS[current.power_last_result] ||
                      current.power_last_result}
                  </Text>
                )}
                <Switch
                  label="短信转发"
                  checked={c.enabled}
                  disabled={op.busy}
                  onChange={(e) => set("enabled", e.target.checked)}
                />
                <Select
                  label="转发方式"
                  value={c.method}
                  data={[
                    { value: "smtp", label: "邮件 SMTP" },
                    { value: "webhook", label: "Webhook（自定义模板）" },
                    { value: "wecom", label: "企业微信机器人" },
                    { value: "dingtalk", label: "钉钉机器人" },
                    { value: "sms", label: "设备 SIM 短信" },
                  ]}
                  allowDeselect={false}
                  disabled={op.busy}
                  onChange={(v) => set("method", v)}
                />
              </Stack>
            </Panel>
            <Panel
              title={
                {
                  smtp: "邮件 SMTP",
                  webhook: "Webhook",
                  wecom: "企业微信机器人",
                  dingtalk: "钉钉机器人",
                  sms: "短信接收号码",
                }[c.method]
              }
              icon={Mail}
            >
              <Stack>
                {c.method === "smtp" && (
                  <>
                    <SimpleGrid cols={{ base: 1, sm: 2 }}>
                      {[
                        ["host", "SMTP 服务器域名"],
                        ["port", "端口 · 465 TLS / 587 STARTTLS"],
                        ["username", "发件邮箱"],
                        ["to", "收件邮箱"],
                      ].map(([k, label]) => (
                        <TextInput
                          label={label}
                          key={k}
                          value={String(c.smtp[k] ?? "")}
                          disabled={op.busy || form.clearSmtp}
                          onChange={(e) =>
                            setForm((f) => ({
                              ...f,
                              config: {
                                ...f.config,
                                smtp: { ...f.config.smtp, [k]: e.target.value },
                              },
                            }))
                          }
                        />
                      ))}
                    </SimpleGrid>
                    <PasswordInput
                      label={
                        c.smtp.password_configured
                          ? "授权码 / 密码 · 留空保留"
                          : "授权码 / 密码"
                      }
                      value={form.smtpPassword}
                      autoComplete="new-password"
                      disabled={op.busy || form.clearSmtp}
                      onChange={(e) =>
                        setForm((f) => ({ ...f, smtpPassword: e.target.value }))
                      }
                    />
                    <Switch
                      label="附带设备信息"
                      checked={c.smtp_forward_device_info}
                      disabled={op.busy}
                      onChange={(e) =>
                        set("smtp_forward_device_info", e.target.checked)
                      }
                    />
                    {c.smtp.password_configured && (
                      <Switch
                        label="清除邮件配置"
                        checked={form.clearSmtp}
                        disabled={op.busy}
                        onChange={(e) => {
                          const clearSmtp = e.target.checked;
                          setForm((f) => ({ ...f, clearSmtp }));
                        }}
                      />
                    )}
                  </>
                )}
                {c.method === "webhook" && (
                  <>
                    {field("webhook_url", "公网 HTTPS 地址", {
                      placeholder: "https://example.com/webhook",
                    })}
                    <Select
                      label="请求体类型（Content-Type）"
                      value={c.webhook_content_type || "application/json"}
                      data={[
                        {
                          value: "application/json",
                          label: "application/json（默认，自动 JSON 转义）",
                        },
                        {
                          value: "application/x-www-form-urlencoded",
                          label:
                            "application/x-www-form-urlencoded（表单编码）",
                        },
                        {
                          value: "text/plain; charset=utf-8",
                          label: "text/plain; charset=utf-8（纯文本）",
                        },
                      ]}
                      allowDeselect={false}
                      disabled={op.busy}
                      onChange={(v) =>
                        set(
                          "webhook_content_type",
                          v === "application/json" ? "" : (v ?? ""),
                        )
                      }
                    />
                    <Stack gap={6}>
                      <Text size="xs" c="dimmed">
                        快捷模板（点击套用）：
                      </Text>
                      <Group gap={6}>
                        {WEBHOOK_PRESETS.map((p) => (
                          <Button
                            key={p.label}
                            size="compact-xs"
                            variant="default"
                            disabled={op.busy}
                            onClick={() => {
                              setForm((f) => ({
                                ...f,
                                config: {
                                  ...f.config,
                                  webhook_content_type:
                                    p.ct === "application/json" ? "" : p.ct,
                                  webhook_body_template: p.body,
                                },
                              }));
                            }}
                          >
                            {p.label}
                          </Button>
                        ))}
                      </Group>
                    </Stack>
                    <Stack gap={6}>
                      <Text size="xs" c="dimmed">
                        可用变量（点击插入，发送时按 Content-Type 自动安全转义）：
                      </Text>
                      <Group gap={6}>
                        {WEBHOOK_VARS.map((v) => (
                          <Button
                            key={v.key}
                            size="compact-xs"
                            variant="light"
                            disabled={op.busy}
                            onClick={() => insertVar(v.key)}
                          >
                            {v.key} · {v.desc}
                          </Button>
                        ))}
                      </Group>
                    </Stack>
                    <Textarea
                      ref={tplRef}
                      label="自定义请求体模板（留空则使用默认 JSON）"
                      placeholder={'例如：{"msg_type":"text","content":{"text":"{{content}}"}}'}
                      value={c.webhook_body_template ?? ""}
                      autosize
                      minRows={4}
                      maxRows={12}
                      disabled={op.busy}
                      styles={{
                        input: {
                          fontFamily: "var(--mantine-font-family-monospace)",
                          fontSize: 12,
                        },
                      }}
                      error={
                        tplPreview && !tplPreview.ok
                          ? `JSON 格式无效：${tplPreview.error}`
                          : undefined
                      }
                      onChange={(e) =>
                        set("webhook_body_template", e.target.value)
                      }
                    />
                    <Switch
                      label="附带设备信息（填充 {{device_info}} 并附加到 {{content}}）"
                      checked={!!c.webhook_forward_device_info}
                      disabled={op.busy}
                      onChange={(e) =>
                        set("webhook_forward_device_info", e.target.checked)
                      }
                    />
                    {tplPreview && (
                      <Stack gap={4}>
                        <Group justify="space-between">
                          <Text size="xs" c="dimmed">
                            发送预览（示例短信）
                          </Text>
                          <Badge
                            size="xs"
                            variant="light"
                            color={tplPreview.ok ? "teal" : "red"}
                          >
                            {tplPreview.ok ? "格式有效" : "JSON 无效"}
                          </Badge>
                        </Group>
                        <Code
                          block
                          style={{
                            maxHeight: 160,
                            overflow: "auto",
                            whiteSpace: "pre-wrap",
                            wordBreak: "break-word",
                          }}
                        >
                          {tplPreview.text}
                        </Code>
                      </Stack>
                    )}
                  </>
                )}
                {c.method === "wecom" && (
                  <>
                    {field("wecom_webhook", "企业微信机器人 Webhook 地址", {
                      placeholder:
                        "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=...",
                    })}
                    <Switch
                      label="附带设备信息"
                      checked={!!c.wecom_forward_device_info}
                      disabled={op.busy}
                      onChange={(e) =>
                        set("wecom_forward_device_info", e.target.checked)
                      }
                    />
                    <Text size="xs" c="dimmed">
                      在企业微信群「添加群机器人」获取 Webhook
                      地址，发送时自动校验企业微信返回状态。
                    </Text>
                  </>
                )}
                {c.method === "dingtalk" && (
                  <>
                    {field("dingtalk_webhook", "机器人 Webhook 地址", {
                      placeholder:
                        "https://oapi.dingtalk.com/robot/send?access_token=...",
                    })}
                    <PasswordInput
                      label={
                        c.dingtalk_secret_configured
                          ? "加签密钥 · 留空保留"
                          : "加签密钥 · 可选（以 SEC 开头）"
                      }
                      value={form.secret}
                      autoComplete="new-password"
                      disabled={op.busy || form.clearSecret}
                      onChange={(e) =>
                        setForm((f) => ({ ...f, secret: e.target.value }))
                      }
                    />
                    <Switch
                      label="附带设备信息"
                      checked={c.dingtalk_forward_device_info}
                      disabled={op.busy}
                      onChange={(e) =>
                        set("dingtalk_forward_device_info", e.target.checked)
                      }
                    />
                    <Text size="xs" c="dimmed">
                      推荐使用钉钉「加签」安全设置（自动与钉钉服务器校时，无需接入
                      NMS）；若使用「自定义关键词」，请确保短信内容或设备备注包含该关键词。
                    </Text>
                    {c.dingtalk_secret_configured && (
                      <Switch
                        label="清除加签密钥"
                        checked={form.clearSecret}
                        disabled={op.busy}
                        onChange={(e) => {
                          const clearSecret = e.target.checked;
                          setForm((f) => ({ ...f, clearSecret }));
                        }}
                      />
                    )}
                  </>
                )}
                {c.method === "sms" && (
                  <>
                    <Textarea
                      label="每行一个号码，最多 3 个"
                      value={form.phones}
                      autosize
                      minRows={3}
                      disabled={op.busy}
                      onChange={(e) =>
                        setForm((f) => ({ ...f, phones: e.target.value }))
                      }
                    />
                    <Switch
                      label="附带设备信息"
                      checked={c.sms_forward_device_info}
                      disabled={op.busy}
                      onChange={(e) =>
                        set("sms_forward_device_info", e.target.checked)
                      }
                    />
                    <Text size="xs" c="dimmed">
                      通过设备 SIM 发送，可能产生费用；发送限制以设备返回为准。
                    </Text>
                    {current?.sms_daily_remaining != null && (
                      <Text size="xs" c="dimmed">
                        今日剩余短信额度 {current.sms_daily_remaining}{" "}
                        条（设备返回，与定时短信共用）
                      </Text>
                    )}
                  </>
                )}
              </Stack>
            </Panel>
            <Panel title="电源通知">
              <Stack>
                <Switch
                  label="电源状态通知"
                  checked={c.power_forward_enabled}
                  disabled={
                    op.busy ||
                    !(current?.power_supported || c.power_forward_enabled)
                  }
                  onChange={(e) =>
                    set("power_forward_enabled", e.target.checked)
                  }
                />
                <Text size="xs" c="dimmed">
                  {current?.power_supported
                    ? "充电状态变化，或电量到达、跨过 5%、20%、40%、60%、80%、100% 时通知"
                    : "设备暂未提供有效电池状态"}
                </Text>
                {!c.enabled && c.power_forward_enabled && (
                  <Text size="xs" c="dimmed">
                    开启并保存短信转发后生效
                  </Text>
                )}
              </Stack>
            </Panel>
            <Panel title="过滤与备注">
              <Stack>
                <SimpleGrid cols={{ base: 1, sm: 2 }}>
                  <Textarea
                    label="号码黑名单 · 每行一个，最多 64 个"
                    value={form.blocked}
                    autosize
                    minRows={3}
                    disabled={op.busy}
                    onChange={(e) =>
                      setForm((f) => ({ ...f, blocked: e.target.value }))
                    }
                  />
                  <Textarea
                    label="关键词黑名单 · 每行一个，最多 32 个"
                    value={form.keywords}
                    autosize
                    minRows={3}
                    disabled={op.busy}
                    onChange={(e) =>
                      setForm((f) => ({ ...f, keywords: e.target.value }))
                    }
                  />
                </SimpleGrid>
                {field("nickname", "设备备注")}
                <Text size="xs" c="dimmed">
                  仅转发新短信，失败不自动重发；设备独立运行，关闭网页仍生效。
                </Text>
                <Group justify="space-between">
                  <Button
                    variant="default"
                    disabled={op.busy || dirty || !current?.enabled}
                    onClick={test}
                  >
                    发送测试消息
                  </Button>
                  <Button loading={op.busy} disabled={!dirty} onClick={save}>
                    保存配置
                  </Button>
                </Group>
              </Stack>
            </Panel>
          </>
        )}
      </LoadState>
    </Stack>
  );
}
