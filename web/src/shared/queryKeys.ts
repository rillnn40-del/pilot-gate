import { queryOptions } from "@tanstack/react-query";

import { ApiClientError, fetchBootstrap } from "./api";
import { type PollIntervalSec, toRefetchInterval } from "./polling";

export interface LogsQueryFilter {
  q?: string;
  status?: "all" | "ok" | "error";
  model?: string;
  scope?: "mine" | "all";
  cursor?: string | null;
  limit?: number;
}

/**
 * 全站唯一 TanStack Query Key 工厂（对齐 docs/contracts.md 第 5 节缓存拓扑）。
 * 包含筛选条件的接口必须将筛选快照完整放入 queryKey，杜绝切筛选串缓存。
 */
export const queryKeys = {
  bootstrap: ["bootstrap"] as const,
  walletOverview: ["wallet", "overview"] as const,
  keys: ["keys"] as const,
  logs: (filters: LogsQueryFilter = {}) => ["logs", filters] as const,
  adminChannels: ["admin", "channels"] as const,
  adminPricings: ["admin", "pricings"] as const,
  adminTenants: ["admin", "tenants"] as const,
  mockScenario: ["__mock", "scenario"] as const,
};

/**
 * L1 冷启动白名单重试策略：
 * - 最多重试 1 次；
 * - 显式排除 AbortError；
 * - 仅网络异常（无 HTTP status）或 408 / 429 / >= 500 重试，401/403/400/404/409/412 绝不重试。
 */
export function shouldRetryQuery(failureCount: number, error: unknown): boolean {
  if (failureCount >= 1) {
    return false;
  }
  if (error && typeof error === "object" && "name" in error) {
    if ((error as { name?: string }).name === "AbortError") {
      return false;
    }
  }
  if (error instanceof ApiClientError) {
    return error.status === 408 || error.status === 429 || error.status >= 500;
  }
  return true;
}

export function bootstrapQueryOptions(pollSec: PollIntervalSec = 15) {
  return queryOptions({
    queryKey: queryKeys.bootstrap,
    queryFn: ({ signal }) => fetchBootstrap(signal),
    refetchInterval: toRefetchInterval(pollSec),
    refetchIntervalInBackground: false,
    refetchOnWindowFocus: false,
    retry: shouldRetryQuery,
  });
}
