import React, { useState } from "react";
import {
  ActionIcon,
  Alert,
  Badge,
  Button,
  Code,
  Group,
  NumberInput,
  SegmentedControl,
  Stack,
  Table,
  Text,
  Textarea,
  TextInput,
} from "@mantine/core";
import { Copy, Globe, Plus, Send, Trash2 } from "lucide-react";
import { copyText } from "./clipboard.js";
import { useOperation, usePageApi } from "./hooks.jsx";
import { Panel, useServices } from "./ui.jsx";

export function ProxyPage() {
  const api = usePageApi();
  const { notify } = useServices();
  const op = useOperation();

  const [method, setMethod] = useState("GET");
  const [url, setUrl] = useState("");
  const [headers, setHeaders] = useState([]);
  const [headerKey, setHeaderKey] = useState("");
  const [headerVal, setHeaderVal] = useState("");
  const [body, setBody] = useState("");
  const [timeoutSecs, setTimeoutSecs] = useState(15);
  const [result, setResult] = useState(null);
  const [error, setError] = useState("");

  function addHeader() {
    const k = headerKey.trim();
    if (!k) return;
    setHeaders((prev) => [...prev, { key: k, value: headerVal }]);
    setHeaderKey("");
    setHeaderVal("");
  }

  async function execute() {
    const target = url.trim();
    if (!target.startsWith("http://") && !target.startsWith("https://")) {
      setError("目标 URL 必须以 http:// 或 https:// 开头");
      return;
    }
    setError("");
    setResult(null);
    const hdrMap = {};
    for (const h of headers) {
      if (h.key.trim()) hdrMap[h.key.trim()] = h.value;
    }
    try {
      const res = await op.run(
        () =>
          api.request("/tools/proxy", {
            method: "POST",
            body: {
              method,
              url: target,
              headers: hdrMap,
              body: method === "GET" || method === "HEAD" ? null : body,
              timeout_secs: Number(timeoutSecs) || 15,
            },
          }),
        { write: false },
      );
      setResult(res);
    } catch (e) {
      setError(e.message || "代理请求失败");
    }
  }

  return (
    <Stack>
      <Panel title="HTTP 代理调试" icon={Globe}>
        <Stack gap="sm">
          <Text size="xs" c="dimmed">
            由设备代为向外网目标发起 HTTP(S) 请求并返回状态码、响应头与正文，用于排查连通性、出口 IP 或接口可达性（自动拒绝内网与本机地址）。
          </Text>
          <SegmentedControl
            size="xs"
            disabled={op.busy}
            value={method}
            onChange={setMethod}
            data={["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"]}
          />
          <Group align="flex-end" wrap="wrap">
            <TextInput
              style={{ flex: 1, minWidth: 220 }}
              label="目标 URL"
              placeholder="https://api.ip.sb/geoip"
              value={url}
              disabled={op.busy}
              onChange={(e) => setUrl(e.currentTarget.value)}
            />
            <NumberInput
              label="超时（秒）"
              min={2}
              max={30}
              value={timeoutSecs}
              disabled={op.busy}
              onChange={(v) => setTimeoutSecs(Number(v) || 15)}
              w={110}
            />
          </Group>

          <Stack gap={6}>
            <Text size="xs" fw={500}>
              自定义请求头
            </Text>
            {headers.map((h, idx) => (
              <Group key={`${h.key}-${idx}`} gap="xs" wrap="nowrap">
                <Code>{h.key}</Code>
                <Text size="xs" c="dimmed" style={{ flex: 1 }} truncate>
                  {h.value}
                </Text>
                <ActionIcon
                  size="sm"
                  variant="subtle"
                  color="red"
                  onClick={() =>
                    setHeaders((prev) => prev.filter((_, i) => i !== idx))
                  }
                >
                  <Trash2 size={14} />
                </ActionIcon>
              </Group>
            ))}
            <Group gap="xs" wrap="wrap">
              <TextInput
                size="xs"
                placeholder="Header 名称（如 User-Agent）"
                value={headerKey}
                onChange={(e) => setHeaderKey(e.currentTarget.value)}
                style={{ flex: 1, minWidth: 140 }}
              />
              <TextInput
                size="xs"
                placeholder="Header 值"
                value={headerVal}
                onChange={(e) => setHeaderVal(e.currentTarget.value)}
                style={{ flex: 1, minWidth: 160 }}
              />
              <Button
                size="xs"
                variant="light"
                leftSection={<Plus size={14} />}
                onClick={addHeader}
              >
                添加
              </Button>
            </Group>
          </Stack>

          {method !== "GET" && method !== "HEAD" && (
            <Textarea
              label="请求体"
              minRows={3}
              autosize
              maxRows={8}
              value={body}
              disabled={op.busy}
              onChange={(e) => setBody(e.currentTarget.value)}
              placeholder='{"hello":"world"}'
            />
          )}

          {error && (
            <Alert color="red" variant="light">
              {error}
            </Alert>
          )}

          <Group>
            <Button
              leftSection={<Send size={14} />}
              loading={op.busy}
              onClick={() => void execute()}
            >
              发送请求
            </Button>
          </Group>
        </Stack>
      </Panel>

      {result && (
        <Panel
          title="响应结果"
          right={
            <Group gap="xs">
              <Badge
                color={
                  result.status >= 200 && result.status < 300
                    ? "teal"
                    : result.status >= 400
                      ? "red"
                      : "blue"
                }
                variant="light"
              >
                HTTP {result.status}
              </Badge>
              <Badge color="gray" variant="light">
                {result.elapsed_ms} ms · {result.bytes} B
              </Badge>
              <Button
                size="compact-xs"
                variant="subtle"
                leftSection={<Copy size={12} />}
                onClick={() =>
                  copyText(result.body || "").then(
                    () => notify("响应体已复制"),
                    () => notify("复制失败", true),
                  )
                }
              >
                复制正文
              </Button>
            </Group>
          }
        >
          <Stack gap="sm">
            {result.truncated && (
              <Alert color="yellow" variant="light">
                响应体超过 256 KiB，已截断展示前 256 KiB。
              </Alert>
            )}
            {(result.headers?.length ?? 0) > 0 && (
              <Table.ScrollContainer minWidth={380}>
                <Table verticalSpacing={4} striped>
                  <Table.Thead>
                    <Table.Tr>
                      <Table.Th>响应头</Table.Th>
                      <Table.Th>值</Table.Th>
                    </Table.Tr>
                  </Table.Thead>
                  <Table.Tbody>
                    {result.headers.map(([k, v], i) => (
                      <Table.Tr key={`${k}-${i}`}>
                        <Table.Td>
                          <Code>{k}</Code>
                        </Table.Td>
                        <Table.Td>
                          <Text size="xs" style={{ wordBreak: "break-all" }}>
                            {v}
                          </Text>
                        </Table.Td>
                      </Table.Tr>
                    ))}
                  </Table.Tbody>
                </Table>
              </Table.ScrollContainer>
            )}
            <Code
              block
              style={{
                maxHeight: 360,
                overflow: "auto",
                whiteSpace: "pre-wrap",
                wordBreak: "break-all",
              }}
            >
              {result.body || "(空响应体)"}
            </Code>
          </Stack>
        </Panel>
      )}
    </Stack>
  );
}
