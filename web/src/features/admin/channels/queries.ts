import {
  type QueryClient,
  queryOptions,
  useMutation,
  useMutationState,
  useQueryClient,
} from "@tanstack/react-query";
import { toast } from "sonner";

import { ApiClientError, apiRequest } from "@/shared/api";
import { type PollIntervalSec, toRefetchInterval } from "@/shared/polling";
import { queryKeys, shouldRetryQuery } from "@/shared/queryKeys";
import type {
  AddChannelKeyRequest,
  ChannelDto,
  ChannelKeyDto,
  CreateChannelRequest,
  ListChannelsResponse,
  TestChannelRequest,
  TestChannelResponse,
  UpdateChannelKeyRequest,
  UpdateChannelRequest,
} from "@/shared/types";

export interface ChannelEnvelope {
  serverNowMs: number;
  channel: ChannelDto;
}

export interface ChannelKeyEnvelope {
  serverNowMs: number;
  key: ChannelKeyDto;
}

export const CHANNEL_MUTATION_KEYS = {
  toggleChannel: ["admin", "channels", "toggle-channel"] as const,
  clearKeyCooldown: ["admin", "channels", "clear-key-cooldown"] as const,
  toggleKey: ["admin", "channels", "toggle-key"] as const,
};

export function fetchAdminChannels(signal?: AbortSignal): Promise<ListChannelsResponse> {
  return apiRequest<ListChannelsResponse>("/admin/channels", { signal });
}

export function createAdminChannel(payload: CreateChannelRequest): Promise<ChannelEnvelope> {
  return apiRequest<ChannelEnvelope>("/admin/channels", {
    method: "POST",
    body: payload,
  });
}

export function updateAdminChannel(
  channelId: string,
  payload: UpdateChannelRequest,
): Promise<ChannelEnvelope> {
  return apiRequest<ChannelEnvelope>(`/admin/channels/${encodeURIComponent(channelId)}`, {
    method: "PATCH",
    body: payload,
  });
}

export function deleteAdminChannel(channelId: string): Promise<void> {
  return apiRequest<void>(`/admin/channels/${encodeURIComponent(channelId)}`, {
    method: "DELETE",
  });
}

export function testAdminChannel(
  channelId: string,
  payload?: TestChannelRequest,
): Promise<TestChannelResponse> {
  return apiRequest<TestChannelResponse>(
    `/admin/channels/${encodeURIComponent(channelId)}/test`,
    {
      method: "POST",
      body: payload ?? {},
    },
  );
}

export function addChannelKey(
  channelId: string,
  payload: AddChannelKeyRequest,
): Promise<ChannelKeyEnvelope> {
  return apiRequest<ChannelKeyEnvelope>(
    `/admin/channels/${encodeURIComponent(channelId)}/keys`,
    {
      method: "POST",
      body: payload,
    },
  );
}

export function clearChannelKeyCooldown(
  channelId: string,
  keyId: string,
): Promise<ChannelKeyEnvelope> {
  return apiRequest<ChannelKeyEnvelope>(
    `/admin/channels/${encodeURIComponent(channelId)}/keys/${encodeURIComponent(keyId)}/clear-cooldown`,
    { method: "POST" },
  );
}

export function updateChannelKey(
  channelId: string,
  keyId: string,
  payload: UpdateChannelKeyRequest,
): Promise<ChannelKeyEnvelope> {
  return apiRequest<ChannelKeyEnvelope>(
    `/admin/channels/${encodeURIComponent(channelId)}/keys/${encodeURIComponent(keyId)}`,
    {
      method: "PATCH",
      body: payload,
    },
  );
}

export function deleteChannelKey(channelId: string, keyId: string): Promise<void> {
  return apiRequest<void>(
    `/admin/channels/${encodeURIComponent(channelId)}/keys/${encodeURIComponent(keyId)}`,
    { method: "DELETE" },
  );
}

function reconcilePolledChannels(
  fresh: ListChannelsResponse,
  queryClient: QueryClient,
): ListChannelsResponse {
  const cached = queryClient.getQueryData<ListChannelsResponse>(queryKeys.adminChannels);
  if (!cached) return fresh;

  const pendingChannelIds = new Set<string>();
  for (const m of queryClient.getMutationCache().findAll({
    mutationKey: CHANNEL_MUTATION_KEYS.toggleChannel,
    status: "pending",
  })) {
    const vars = m.state.variables as Partial<ToggleChannelVars> | undefined;
    if (vars?.channelId) pendingChannelIds.add(vars.channelId);
  }

  const pendingKeyIds = new Set<string>();
  for (const m of queryClient.getMutationCache().findAll({
    mutationKey: CHANNEL_MUTATION_KEYS.toggleKey,
    status: "pending",
  })) {
    const vars = m.state.variables as Partial<ToggleChannelKeyVars> | undefined;
    if (vars?.keyId) pendingKeyIds.add(vars.keyId);
  }

  const prevById = new Map(cached.channels.map((ch) => [ch.id, ch]));
  return {
    serverNowMs: fresh.serverNowMs,
    channels: fresh.channels.map((item) => {
      const prev = prevById.get(item.id);
      if (!prev) return item;
      const baseChannel = prev.version > item.version ? prev : item;
      const prevKeyById = new Map(prev.keys.map((k) => [k.id, k]));
      return {
        ...baseChannel,
        enabled: pendingChannelIds.has(item.id) ? prev.enabled : baseChannel.enabled,
        keys: baseChannel.keys.map((k) => {
          const prevKey = prevKeyById.get(k.id);
          return prevKey && pendingKeyIds.has(k.id) ? { ...k, enabled: prevKey.enabled } : k;
        }),
      };
    }),
  };
}

export function adminChannelsQueryOptions(pollSec: PollIntervalSec, queryClient?: QueryClient) {
  return queryOptions({
    queryKey: queryKeys.adminChannels,
    queryFn: async ({ signal }) => {
      const fresh = await fetchAdminChannels(signal);
      return queryClient ? reconcilePolledChannels(fresh, queryClient) : fresh;
    },
    refetchInterval: toRefetchInterval(pollSec),
    refetchIntervalInBackground: false,
    refetchOnWindowFocus: false,
    retry: shouldRetryQuery,
  });
}

export function formatApiErrorMessage(err: unknown, fallback: string): string {
  if (err instanceof ApiClientError) {
    return err.message || fallback;
  }
  return fallback;
}

export interface ToggleChannelVars {
  channelId: string;
  expectedVersion: number;
  enabled: boolean;
  channelName: string;
}

export function useToggleChannelMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationKey: CHANNEL_MUTATION_KEYS.toggleChannel,
    mutationFn: ({ channelId, expectedVersion, enabled }: ToggleChannelVars) =>
      updateAdminChannel(channelId, { expectedVersion, enabled }),
    onMutate: async ({ channelId, enabled }) => {
      await queryClient.cancelQueries({ queryKey: queryKeys.adminChannels });
      const prev = queryClient.getQueryData<ListChannelsResponse>(queryKeys.adminChannels);
      const prevEnabled = prev?.channels.find((ch) => ch.id === channelId)?.enabled;
      if (prev) {
        queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, {
          ...prev,
          channels: prev.channels.map((ch) => (ch.id === channelId ? { ...ch, enabled } : ch)),
        });
      }
      return { prevEnabled };
    },
    onSuccess: (res, vars) => {
      queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, (old) =>
        old
          ? {
              serverNowMs: res.serverNowMs,
              channels: old.channels.map((ch) => (ch.id === res.channel.id ? res.channel : ch)),
            }
          : old,
      );
      toast.success(vars.enabled ? `已启用渠道「${vars.channelName}」` : `已停用渠道「${vars.channelName}」`);
    },
    onError: (err, vars, ctx) => {
      if (ctx?.prevEnabled !== undefined) {
        queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, (curr) =>
          curr
            ? {
                ...curr,
                channels: curr.channels.map((ch) =>
                  ch.id === vars.channelId ? { ...ch, enabled: ctx.prevEnabled! } : ch,
                ),
              }
            : curr,
        );
      }
      toast.error(formatApiErrorMessage(err, "切换渠道状态失败"));
    },
    onSettled: () => {
      if (queryClient.isMutating({ mutationKey: CHANNEL_MUTATION_KEYS.toggleChannel }) <= 1) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.adminChannels });
      }
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
    },
  });
}

export function usePendingChannelToggleIds(): Set<string> {
  const ids = useMutationState({
    filters: { mutationKey: CHANNEL_MUTATION_KEYS.toggleChannel, status: "pending" },
    select: (m) => (m.state.variables as ToggleChannelVars | undefined)?.channelId,
  });
  return new Set(ids.filter((id): id is string => typeof id === "string"));
}

export interface ClearCooldownVars {
  channelId: string;
  keyId: string;
  keyLabel: string;
}

export function useClearKeyCooldownMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationKey: CHANNEL_MUTATION_KEYS.clearKeyCooldown,
    mutationFn: ({ channelId, keyId }: ClearCooldownVars) =>
      clearChannelKeyCooldown(channelId, keyId),
    onMutate: async () => {
      await queryClient.cancelQueries({ queryKey: queryKeys.adminChannels });
    },
    onSuccess: (res, vars) => {
      queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, (old) => {
        if (!old) return old;
        return {
          serverNowMs: res.serverNowMs,
          channels: old.channels.map((ch) =>
            ch.id !== vars.channelId
              ? ch
              : {
                  ...ch,
                  keys: ch.keys.map((k) => (k.id === res.key.id ? res.key : k)),
                },
          ),
        };
      });
      toast.success(`已解除密钥「${vars.keyLabel}」冷却状态`);
    },
    onError: (err) => {
      toast.error(formatApiErrorMessage(err, "解除冷却失败，请重试"));
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminChannels });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
    },
  });
}

export function usePendingClearCooldownKeyIds(): Set<string> {
  const ids = useMutationState({
    filters: { mutationKey: CHANNEL_MUTATION_KEYS.clearKeyCooldown, status: "pending" },
    select: (m) => (m.state.variables as ClearCooldownVars | undefined)?.keyId,
  });
  return new Set(ids.filter((id): id is string => typeof id === "string"));
}

export interface ToggleChannelKeyVars {
  channelId: string;
  keyId: string;
  enabled: boolean;
  keyLabel: string;
}

export function useToggleChannelKeyMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationKey: CHANNEL_MUTATION_KEYS.toggleKey,
    mutationFn: ({ channelId, keyId, enabled }: ToggleChannelKeyVars) =>
      updateChannelKey(channelId, keyId, { enabled }),
    onMutate: async ({ channelId, keyId, enabled }) => {
      await queryClient.cancelQueries({ queryKey: queryKeys.adminChannels });
      const prev = queryClient.getQueryData<ListChannelsResponse>(queryKeys.adminChannels);
      const prevEnabled = prev?.channels
        .find((ch) => ch.id === channelId)
        ?.keys.find((k) => k.id === keyId)?.enabled;
      if (prev) {
        queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, {
          ...prev,
          channels: prev.channels.map((ch) =>
            ch.id !== channelId
              ? ch
              : {
                  ...ch,
                  keys: ch.keys.map((k) => (k.id === keyId ? { ...k, enabled } : k)),
                },
          ),
        });
      }
      return { prevEnabled };
    },
    onSuccess: (res, vars) => {
      queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, (old) => {
        if (!old) return old;
        return {
          serverNowMs: res.serverNowMs,
          channels: old.channels.map((ch) =>
            ch.id !== vars.channelId
              ? ch
              : {
                  ...ch,
                  keys: ch.keys.map((k) => (k.id === res.key.id ? res.key : k)),
                },
          ),
        };
      });
      toast.success(vars.enabled ? `已启用密钥「${vars.keyLabel}」` : `已停用密钥「${vars.keyLabel}」`);
    },
    onError: (err, vars, ctx) => {
      if (ctx?.prevEnabled !== undefined) {
        queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, (curr) =>
          curr
            ? {
                ...curr,
                channels: curr.channels.map((ch) =>
                  ch.id !== vars.channelId
                    ? ch
                    : {
                        ...ch,
                        keys: ch.keys.map((k) =>
                          k.id === vars.keyId ? { ...k, enabled: ctx.prevEnabled! } : k,
                        ),
                      },
                ),
              }
            : curr,
        );
      }
      toast.error(formatApiErrorMessage(err, "更新号池密钥状态失败"));
    },
    onSettled: () => {
      if (queryClient.isMutating({ mutationKey: CHANNEL_MUTATION_KEYS.toggleKey }) <= 1) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.adminChannels });
      }
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
    },
  });
}

export function usePendingChannelKeyToggleIds(): Set<string> {
  const ids = useMutationState({
    filters: { mutationKey: CHANNEL_MUTATION_KEYS.toggleKey, status: "pending" },
    select: (m) => (m.state.variables as ToggleChannelKeyVars | undefined)?.keyId,
  });
  return new Set(ids.filter((id): id is string => typeof id === "string"));
}
