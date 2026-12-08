import React from "react";
import {
  Alert,
  Box,
  Button,
  Card,
  Group,
  SimpleGrid,
  Stack,
  Text,
} from "@mantine/core";
import { RefreshCw } from "lucide-react";

export function PageSkeleton() {
  return (
    <Stack
      gap="md"
      className="page-skeleton"
      role="status"
      aria-busy="true"
      aria-label="正在读取设备数据"
    >
      <Card withBorder radius="lg" padding="lg" className="panel skeleton-panel">
        <Group justify="space-between" wrap="nowrap" mb="lg">
          <Group gap={10} wrap="nowrap">
            <Box className="skeleton-bar skeleton-icon" />
            <Stack gap={6}>
              <Box className="skeleton-bar" style={{ width: 132, height: 14 }} />
              <Box className="skeleton-bar is-soft" style={{ width: 210, height: 11 }} />
            </Stack>
          </Group>
          <Box className="skeleton-bar is-soft" style={{ width: 64, height: 26, borderRadius: 8 }} />
        </Group>
        <SimpleGrid cols={{ base: 2, md: 4 }} spacing="lg" verticalSpacing="md">
          {[78, 92, 66, 84].map((w, i) => (
            <Stack key={i} gap={8}>
              <Box className="skeleton-bar is-soft" style={{ width: 52, height: 10 }} />
              <Box className="skeleton-bar" style={{ width: `${w}%`, height: 16 }} />
            </Stack>
          ))}
        </SimpleGrid>
      </Card>
      <Card withBorder radius="lg" padding="lg" className="panel skeleton-panel">
        <Group justify="space-between" wrap="nowrap" mb="md">
          <Box className="skeleton-bar" style={{ width: 116, height: 14 }} />
          <Box className="skeleton-bar is-soft" style={{ width: 76, height: 12 }} />
        </Group>
        <Stack gap={14}>
          {[68, 86, 54].map((w, i) => (
            <Group key={i} justify="space-between" wrap="nowrap" gap="md">
              <Box className="skeleton-bar" style={{ width: `${w}%`, height: 13 }} />
              <Box className="skeleton-bar is-soft" style={{ width: 56, height: 13, flexShrink: 0 }} />
            </Group>
          ))}
        </Stack>
      </Card>
    </Stack>
  );
}

export function LoadState({ resource, children }) {
  return (
    <>
      {resource.error && (
        <Alert color="red" role="alert">
          <Stack gap="sm">
            <Text size="sm">{resource.error}</Text>
            <Button variant="light" size="xs" onClick={resource.refresh}>
              重新读取
            </Button>
          </Stack>
        </Alert>
      )}
      {!resource.data && resource.loading ? (
        <PageSkeleton />
      ) : resource.data ? (
        children
      ) : null}
    </>
  );
}
export function RefreshButton({ resource, disabled = false }) {
  return (
    <Button
      variant="default"
      size="xs"
      loading={resource.loading}
      disabled={disabled}
      leftSection={<RefreshCw size={13} />}
      onClick={resource.refresh}
    >
      刷新
    </Button>
  );
}
