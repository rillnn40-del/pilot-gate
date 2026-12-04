import {
  type QueryClient,
  queryOptions,
  useMutation,
  useMutationState,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { useCallback, useSyncExternalStore } from "react";
import { toast } from "sonner";

import { ApiClientError, apiRequest } from "@/shared/api";
import { type PollIntervalSec, toRefetchInterval } from "@/shared/polling";
import { queryKeys, shouldRetryQuery } from "@/shared/queryKeys";
import type {
  CreateKeyRequest,
  CreateKeyResponse,
  ListKeysResponse,
  UpdateKeyRequest,
  UpdateKeyResponse,
  VirtualKeyDto,
} from "@/shared/types";

import type { KeyFilterCriteria, KeyStatusFilter } from "./keysModel";

export const TOGGLE_KEY_MUTATION_KEY = ["keys", "toggle"] as const;

export interface ToggleKeyVariables {
  id: string;
  enabled: boolean;
  expectedVersion: number;
  name: string;
}

export interface UpdateKeyVariables {
  id: string;
  payload: UpdateKeyRequest;
}

/* ---------- 管控面 Slice 3 REST 客户端方法 ---------- */

export function fetchVirtualKeys(signal?: AbortSignal): Promise<ListKeysResponse> {
  return apiRequest<ListKeysResponse>("/keys", { signal });
}

export function createVirtualKey(payload: CreateKeyRequest): Promise<CreateKeyResponse> {
  return apiRequest<CreateKeyResponse>("/keys", {
    method: "POST",
    body: payload,
  });
}

export function updateVirtualKey(id: string, payload: UpdateKeyRequest): Promise<UpdateKeyResponse> {
  return apiRequest<UpdateKeyResponse>(`/keys/${encodeURIComponent(id)}`, {
    method: "PATCH",
    body: payload,
  });
}

export function revokeVirtualKey(id: string): Promise<void> {
  return apiRequest<void>(`/keys/${encodeURIComponent(id)}`, {
    method: "DELETE",
  });
}

/**
 * 合并后台轮询快照时跳过正在乐观启停中的目标 ID 并防旧版本号回退（L1 第 3.1 节契约）。
 */
function reconcilePolledKeys(
  fresh: ListKeysResponse,
  queryClient: QueryClient | undefined,
): ListKeysResponse {
  if (!queryClient) return fresh;
  const cached = queryClient.getQueryData<ListKeysResponse>(queryKeys.keys);
  if (!cached) return fresh;

  const pendingMutations = queryClient.getMutationCache().findAll({
    mutationKey: TOGGLE_KEY_MUTATION_KEY,
    status: "pending",
  });
  const mutatingIds = new Set<string>();
  for (const m of pendingMutations) {
    const vars = m.state.variables as Partial<ToggleKeyVariables> | undefined;
    if (vars?.id) mutatingIds.add(vars.id);
  }

  const cachedById = new Map<string, VirtualKeyDto>(cached.keys.map((k) => [k.id, k]));

  const reconciled = fresh.keys.map((incoming) => {
    const prev = cachedById.get(incoming.id);
    if (!prev) return incoming;
    if (mutatingIds.has(incoming.id)) {
      return { ...incoming, enabled: prev.enabled };
    }
    if (prev.version > incoming.version) {
      return prev;
    }
    return incoming;
  });

  return {
    serverNowMs: fresh.serverNowMs,
    keys: reconciled,
  };
}

export function keysQueryOptions(pollSec: PollIntervalSec = 15, queryClient?: QueryClient) {
  return queryOptions({
    queryKey: queryKeys.keys,
    queryFn: async ({ signal }) => {
      const fresh = await fetchVirtualKeys(signal);
      return reconcilePolledKeys(fresh, queryClient);
    },
    refetchInterval: toRefetchInterval(pollSec),
    refetchIntervalInBackground: false,
    refetchOnWindowFocus: false,
    retry: shouldRetryQuery,
  });
}

export function useKeysQuery(pollSec: PollIntervalSec) {
  const queryClient = useQueryClient();
  return useQuery(keysQueryOptions(pollSec, queryClient));
}

/**
 * 按目标 Key ID 乐观启停 + cancelQueries 防在途轮询冲回旧值。
 */
export function useToggleKeyMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationKey: TOGGLE_KEY_MUTATION_KEY,
    mutationFn: ({ id, enabled, expectedVersion }: ToggleKeyVariables) =>
      updateVirtualKey(id, { expectedVersion, enabled }),
    onMutate: async ({ id, enabled }) => {
      await queryClient.cancelQueries({ queryKey: queryKeys.keys });
      const previous = queryClient.getQueryData<ListKeysResponse>(queryKeys.keys);
      const prevEnabled = previous?.keys.find((k) => k.id === id)?.enabled;
      if (previous) {
        queryClient.setQueryData<ListKeysResponse>(queryKeys.keys, {
          ...previous,
          keys: previous.keys.map((k) => (k.id === id ? { ...k, enabled } : k)),
        });
      }
      return { prevEnabled };
    },
    onSuccess: (res) => {
      queryClient.setQueryData<ListKeysResponse>(queryKeys.keys, (old) => {
        if (!old) return { serverNowMs: res.serverNowMs, keys: [res.key] };
        return {
          serverNowMs: res.serverNowMs,
          keys: old.keys.map((k) => (k.id === res.key.id ? res.key : k)),
        };
      });
      toast.success(
        res.key.enabled ? `已启用子密钥「${res.key.name}」` : `已停用子密钥「${res.key.name}」`,
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
    },
    onError: (err, vars, ctx) => {
      if (ctx?.prevEnabled !== undefined) {
        queryClient.setQueryData<ListKeysResponse>(queryKeys.keys, (curr) =>
          curr
            ? {
                ...curr,
                keys: curr.keys.map((k) =>
                  k.id === vars.id ? { ...k, enabled: ctx.prevEnabled! } : k,
                ),
              }
            : curr,
        );
      }
      const msg =
        err instanceof ApiClientError ? err.message : "网络或服务暂时不可用，已回滚原状态";
      toast.error(`切换「${vars.name}」启停状态失败`, { description: msg });
    },
    onSettled: () => {
      if (queryClient.isMutating({ mutationKey: TOGGLE_KEY_MUTATION_KEY }) <= 1) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.keys });
      }
    },
  });
}

/**
 * 从 TanStack Query MutationCache 原生派生正在切换启停的目标 Key ID 集合（零全局锁）。
 */
export function usePendingToggleKeyIds(): ReadonlySet<string> {
  const rawIds = useMutationState({
    filters: { mutationKey: TOGGLE_KEY_MUTATION_KEY, status: "pending" },
    select: (mutation) =>
      (mutation.state.variables as Partial<ToggleKeyVariables> | undefined)?.id,
  });
  return new Set(rawIds.filter((id): id is string => typeof id === "string"));
}

export function useCreateKeyMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationKey: ["keys", "create"],
    mutationFn: (payload: CreateKeyRequest) => createVirtualKey(payload),
    onSuccess: (res) => {
      queryClient.setQueryData<ListKeysResponse>(queryKeys.keys, (old) => ({
        serverNowMs: res.serverNowMs,
        keys: old ? [res.key, ...old.keys.filter((k) => k.id !== res.key.id)] : [res.key],
      }));
      void queryClient.invalidateQueries({ queryKey: queryKeys.keys });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
    },
  });
}

export function useUpdateKeyMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationKey: ["keys", "update"],
    mutationFn: ({ id, payload }: UpdateKeyVariables) => updateVirtualKey(id, payload),
    onSuccess: (res) => {
      queryClient.setQueryData<ListKeysResponse>(queryKeys.keys, (old) => {
        if (!old) return { serverNowMs: res.serverNowMs, keys: [res.key] };
        return {
          serverNowMs: res.serverNowMs,
          keys: old.keys.map((k) => (k.id === res.key.id ? res.key : k)),
        };
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.keys });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
    },
  });
}

export function useRevokeKeyMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationKey: ["keys", "revoke"],
    mutationFn: (id: string) => revokeVirtualKey(id),
    onSuccess: (_data, revokedId) => {
      queryClient.setQueryData<ListKeysResponse>(queryKeys.keys, (old) => {
        if (!old) return old;
        return {
          ...old,
          keys: old.keys.filter((k) => k.id !== revokedId),
        };
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.keys });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
    },
  });
}

/* ---------- 跨视图保活的搜索与筛选快照（按会话 userId 隔离） ---------- */

const DEFAULT_FILTER: KeyFilterCriteria = { query: "", status: "all" };
const FILTER_EVENT = "pilot-keys-filter-change";
const filtersByUser = new Map<string, KeyFilterCriteria>();

function readInitialFilterForUser(userId: string): KeyFilterCriteria {
  const existing = filtersByUser.get(userId);
  if (existing) return existing;

  if (typeof window !== "undefined") {
    const params = new URLSearchParams(window.location.search);
    const urlQuery = params.get("q") ?? "";
    const rawStatus = params.get("status");
    const status: KeyStatusFilter =
      rawStatus === "active" || rawStatus === "disabled" || rawStatus === "expired"
        ? rawStatus
        : "all";
    if (urlQuery || status !== "all") {
      const seeded: KeyFilterCriteria = { query: urlQuery, status };
      filtersByUser.set(userId, seeded);
      return seeded;
    }
  }

  return DEFAULT_FILTER;
}

function subscribeKeysFilter(onStoreChange: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  window.addEventListener(FILTER_EVENT, onStoreChange);
  return () => window.removeEventListener(FILTER_EVENT, onStoreChange);
}

export function useKeysFilterStore(userId: string | undefined): {
  filter: KeyFilterCriteria;
  setQuery: (nextQuery: string) => void;
  setStatus: (nextStatus: KeyStatusFilter) => void;
  clearFilter: () => void;
} {
  const key = userId ?? "__default__";

  const filter = useSyncExternalStore(
    subscribeKeysFilter,
    () => readInitialFilterForUser(key),
    () => DEFAULT_FILTER,
  );

  const update = useCallback(
    (patch: Partial<KeyFilterCriteria>) => {
      const current = readInitialFilterForUser(key);
      const next: KeyFilterCriteria = { ...current, ...patch };
      filtersByUser.set(key, next);
      if (typeof window !== "undefined") {
        window.dispatchEvent(new Event(FILTER_EVENT));
      }
    },
    [key],
  );

  const setQuery = useCallback((nextQuery: string) => update({ query: nextQuery }), [update]);
  const setStatus = useCallback(
    (nextStatus: KeyStatusFilter) => update({ status: nextStatus }),
    [update],
  );
  const clearFilter = useCallback(
    () => update({ query: "", status: "all" }),
    [update],
  );

  return { filter, setQuery, setStatus, clearFilter };
}
