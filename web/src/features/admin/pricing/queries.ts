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
  ListPricingsResponse,
  ModelPricingDto,
  UpsertPricingRequest,
} from "@/shared/types";

export interface PricingEnvelope {
  serverNowMs: number;
  pricing: ModelPricingDto;
}

export const PRICING_MUTATION_KEYS = {
  togglePricing: ["admin", "pricings", "toggle"] as const,
};

export function fetchAdminPricings(signal?: AbortSignal): Promise<ListPricingsResponse> {
  return apiRequest<ListPricingsResponse>("/admin/pricings", { signal });
}

export function upsertAdminPricing(
  modelId: string,
  payload: UpsertPricingRequest,
): Promise<PricingEnvelope> {
  return apiRequest<PricingEnvelope>(`/admin/pricings/${encodeURIComponent(modelId)}`, {
    method: "PUT",
    body: payload,
  });
}

export function deleteAdminPricing(modelId: string): Promise<void> {
  return apiRequest<void>(`/admin/pricings/${encodeURIComponent(modelId)}`, {
    method: "DELETE",
  });
}

function reconcilePolledPricings(
  fresh: ListPricingsResponse,
  queryClient: QueryClient,
): ListPricingsResponse {
  const cached = queryClient.getQueryData<ListPricingsResponse>(queryKeys.adminPricings);
  if (!cached) return fresh;

  const pendingModelIds = new Set<string>();
  for (const m of queryClient.getMutationCache().findAll({
    mutationKey: PRICING_MUTATION_KEYS.togglePricing,
    status: "pending",
  })) {
    const vars = m.state.variables as Partial<TogglePricingVars> | undefined;
    if (vars?.pricing?.modelId) pendingModelIds.add(vars.pricing.modelId);
  }
  if (pendingModelIds.size === 0) return fresh;

  const prevById = new Map(cached.pricings.map((p) => [p.modelId, p]));
  return {
    serverNowMs: fresh.serverNowMs,
    pricings: fresh.pricings.map((item) => {
      const prev = prevById.get(item.modelId);
      return prev && pendingModelIds.has(item.modelId) ? { ...item, enabled: prev.enabled } : item;
    }),
  };
}

export function adminPricingsQueryOptions(pollSec: PollIntervalSec, queryClient?: QueryClient) {
  return queryOptions({
    queryKey: queryKeys.adminPricings,
    queryFn: async ({ signal }) => {
      const fresh = await fetchAdminPricings(signal);
      return queryClient ? reconcilePolledPricings(fresh, queryClient) : fresh;
    },
    refetchInterval: toRefetchInterval(pollSec),
    refetchIntervalInBackground: false,
    refetchOnWindowFocus: false,
    retry: shouldRetryQuery,
  });
}

export function formatPricingApiError(err: unknown, fallback: string): string {
  if (err instanceof ApiClientError) {
    return err.message || fallback;
  }
  return fallback;
}

export interface TogglePricingVars {
  pricing: ModelPricingDto;
  enabled: boolean;
}

export function useTogglePricingMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationKey: PRICING_MUTATION_KEYS.togglePricing,
    mutationFn: ({ pricing, enabled }: TogglePricingVars) =>
      upsertAdminPricing(pricing.modelId, {
        displayName: pricing.displayName,
        inputNanoPer1m: pricing.inputNanoPer1m,
        cachedInputNanoPer1m: pricing.cachedInputNanoPer1m,
        outputNanoPer1m: pricing.outputNanoPer1m,
        enabled,
      }),
    onMutate: async ({ pricing, enabled }) => {
      await queryClient.cancelQueries({ queryKey: queryKeys.adminPricings });
      const prev = queryClient.getQueryData<ListPricingsResponse>(queryKeys.adminPricings);
      const prevEnabled = prev?.pricings.find((p) => p.modelId === pricing.modelId)?.enabled;
      if (prev) {
        queryClient.setQueryData<ListPricingsResponse>(queryKeys.adminPricings, {
          ...prev,
          pricings: prev.pricings.map((item) =>
            item.modelId === pricing.modelId ? { ...item, enabled } : item,
          ),
        });
      }
      return { prevEnabled };
    },
    onSuccess: (res, vars) => {
      queryClient.setQueryData<ListPricingsResponse>(queryKeys.adminPricings, (old) =>
        old
          ? {
              serverNowMs: res.serverNowMs,
              pricings: old.pricings.map((item) =>
                item.modelId === res.pricing.modelId ? res.pricing : item,
              ),
            }
          : old,
      );
      toast.success(
        vars.enabled
          ? `已启用模型「${vars.pricing.modelId}」`
          : `已停用模型「${vars.pricing.modelId}」`,
      );
    },
    onError: (err, vars, ctx) => {
      if (ctx?.prevEnabled !== undefined) {
        queryClient.setQueryData<ListPricingsResponse>(queryKeys.adminPricings, (curr) =>
          curr
            ? {
                ...curr,
                pricings: curr.pricings.map((item) =>
                  item.modelId === vars.pricing.modelId
                    ? { ...item, enabled: ctx.prevEnabled! }
                    : item,
                ),
              }
            : curr,
        );
      }
      toast.error(formatPricingApiError(err, "切换模型启用状态失败"));
    },
    onSettled: () => {
      if (queryClient.isMutating({ mutationKey: PRICING_MUTATION_KEYS.togglePricing }) <= 1) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.adminPricings });
      }
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
    },
  });
}

export function usePendingPricingToggleIds(): Set<string> {
  const ids = useMutationState({
    filters: { mutationKey: PRICING_MUTATION_KEYS.togglePricing, status: "pending" },
    select: (m) => (m.state.variables as TogglePricingVars | undefined)?.pricing.modelId,
  });
  return new Set(ids.filter((id): id is string => typeof id === "string"));
}
