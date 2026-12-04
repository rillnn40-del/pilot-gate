import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useRouter } from "@tanstack/react-router";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { toast } from "sonner";

import { ApiClientError, apiRequest } from "@/shared/api";
import { type PollIntervalSec, toRefetchInterval } from "@/shared/polling";
import { type LogsQueryFilter, queryKeys, shouldRetryQuery } from "@/shared/queryKeys";
import type { ListLogsResponse, UsageLogDto } from "@/shared/types";

import {
  buildLogsUrlSearch,
  type LogScopeFilter,
  type LogStatusFilter,
  type LogsUrlFilterState,
  mergeLogPages,
  parseLogsUrlSearch,
  toLogsApiQueryFilter,
} from "./logsModel";

export function fetchUsageLogs(
  filters: LogsQueryFilter,
  signal?: AbortSignal,
): Promise<ListLogsResponse> {
  const params = new URLSearchParams();
  if (typeof filters.limit === "number" && Number.isFinite(filters.limit)) {
    params.set("limit", String(filters.limit));
  }
  if (filters.cursor) {
    params.set("cursor", filters.cursor);
  }
  if (filters.q && filters.q.trim().length > 0) {
    params.set("q", filters.q.trim());
  }
  if (filters.status && filters.status !== "all") {
    params.set("status", filters.status);
  }
  if (filters.model && filters.model.trim().length > 0) {
    params.set("model", filters.model.trim());
  }
  if (filters.scope) {
    params.set("scope", filters.scope);
  }

  const qs = params.toString();
  return apiRequest<ListLogsResponse>(qs ? `/logs?${qs}` : "/logs", { signal });
}

export interface UseLogsUrlFiltersResult {
  urlState: LogsUrlFilterState;
  apiFilter: LogsQueryFilter;
  clearEpoch: number;
  setQuery: (nextRawQuery: string) => void;
  setStatus: (nextStatus: LogStatusFilter) => void;
  setModel: (nextModel: string) => void;
  setScope: (nextScope: LogScopeFilter) => void;
  clearFilters: () => void;
}

/**
 * 路由 URL 查询参数双向同步钩子（history: replace）：
 * - 输入框侧保留尾随空格（如 "gpt-4o " -> ?q=gpt-4o+）；
 * - 传给 queryKeys.logs(filters) 的 apiFilter 经 .trim() 归一化；
 * - 保留 __scenario 等其他无关 URL 查询参数。
 */
export function useLogsUrlFilters(isAdmin: boolean): UseLogsUrlFiltersResult {
  const router = useRouter();
  const [clearEpoch, setClearEpoch] = useState(0);

  const searchStr = useSyncExternalStore(
    router.history.subscribe,
    () => router.history.location.search,
    () => "",
  );

  const urlState = parseLogsUrlSearch(searchStr, isAdmin);
  const apiFilter = toLogsApiQueryFilter(urlState, isAdmin);

  const applyPatch = useCallback(
    (patch: Partial<LogsUrlFilterState>) => {
      const loc = router.history.location;
      const nextSearch = buildLogsUrlSearch(loc.search, patch, isAdmin);
      const nextHref = `${loc.pathname}${nextSearch ? `?${nextSearch}` : ""}${loc.hash}`;
      router.history.replace(nextHref);
      router.history.flush();
    },
    [isAdmin, router.history],
  );

  const setQuery = useCallback((nextRawQuery: string) => applyPatch({ q: nextRawQuery }), [applyPatch]);
  const setStatus = useCallback((nextStatus: LogStatusFilter) => applyPatch({ status: nextStatus }), [applyPatch]);
  const setModel = useCallback((nextModel: string) => applyPatch({ model: nextModel }), [applyPatch]);
  const setScope = useCallback((nextScope: LogScopeFilter) => applyPatch({ scope: nextScope }), [applyPatch]);

  const clearFilters = useCallback(() => {
    setClearEpoch((n) => n + 1);
    applyPatch({ q: "", status: "all", model: "" });
  }, [applyPatch]);

  return {
    urlState,
    apiFilter,
    clearEpoch,
    setQuery,
    setStatus,
    setModel,
    setScope,
    clearFilters,
  };
}

interface AppendedCursorState {
  signature: string;
  extraItems: UsageLogDto[];
  tailCursor: string | null | undefined;
}

export function usePaginatedLogsQuery(apiFilter: LogsQueryFilter, pollSec: PollIntervalSec) {
  const signature = JSON.stringify(apiFilter);

  const [appended, setAppended] = useState<AppendedCursorState>(() => ({
    signature,
    extraItems: [],
    tailCursor: undefined,
  }));
  const [loadingSignature, setLoadingSignature] = useState<string | null>(null);
  const isLoadingMore = loadingSignature === signature;
  const activeSignatureRef = useRef(signature);
  const loadMoreAbortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    activeSignatureRef.current = signature;
    if (loadMoreAbortRef.current) {
      loadMoreAbortRef.current.abort();
      loadMoreAbortRef.current = null;
    }
    return () => {
      if (loadMoreAbortRef.current) {
        loadMoreAbortRef.current.abort();
        loadMoreAbortRef.current = null;
      }
    };
  }, [signature]);

  if (appended.signature !== signature) {
    setAppended({
      signature,
      extraItems: [],
      tailCursor: undefined,
    });
  }

  const headQuery = useQuery({
    queryKey: queryKeys.logs(apiFilter),
    queryFn: ({ signal }) => fetchUsageLogs(apiFilter, signal),
    placeholderData: keepPreviousData,
    refetchInterval: toRefetchInterval(pollSec),
    refetchIntervalInBackground: false,
    refetchOnWindowFocus: false,
    retry: shouldRetryQuery,
  });

  const effectiveExtra = appended.signature === signature ? appended.extraItems : [];
  const effectiveTailCursor = appended.signature === signature ? appended.tailCursor : undefined;

  const items: UsageLogDto[] = headQuery.data
    ? mergeLogPages(headQuery.data.items, effectiveExtra)
    : [];

  const nextCursor: string | null =
    effectiveTailCursor !== undefined ? effectiveTailCursor : (headQuery.data?.nextCursor ?? null);

  const loadMore = useCallback(async () => {
    if (!nextCursor || isLoadingMore) return;
    const reqSignature = signature;
    loadMoreAbortRef.current?.abort();
    const controller = new AbortController();
    loadMoreAbortRef.current = controller;
    setLoadingSignature(reqSignature);
    try {
      const nextPage = await fetchUsageLogs(
        {
          ...apiFilter,
          cursor: nextCursor,
        },
        controller.signal,
      );
      if (activeSignatureRef.current !== reqSignature || controller.signal.aborted) {
        return;
      }
      setAppended((prev) => {
        const baseExtra = prev.signature === reqSignature ? prev.extraItems : [];
        return {
          signature: reqSignature,
          extraItems: mergeLogPages(baseExtra, nextPage.items),
          tailCursor: nextPage.nextCursor,
        };
      });
    } catch (err) {
      const isAborted =
        controller.signal.aborted ||
        activeSignatureRef.current !== reqSignature ||
        (err !== null &&
          typeof err === "object" &&
          "name" in err &&
          (err as { name?: unknown }).name === "AbortError");
      if (isAborted) {
        return;
      }
      const message =
        err instanceof ApiClientError ? err.message : "加载更多历史调用记录失败，请稍后重试";
      toast.error("加载历史记录失败", { description: message });
    } finally {
      if (loadMoreAbortRef.current === controller) {
        loadMoreAbortRef.current = null;
        setLoadingSignature((curr) => (curr === reqSignature ? null : curr));
      }
    }
  }, [apiFilter, isLoadingMore, nextCursor, signature]);

  return {
    headQuery,
    items,
    nextCursor,
    isLoadingMore,
    loadMore,
  };
}
