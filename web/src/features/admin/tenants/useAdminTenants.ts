import { queryOptions, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useState, useSyncExternalStore } from "react";

import { apiRequest } from "@/shared/api";
import { type PollIntervalSec, toRefetchInterval, usePollInterval } from "@/shared/polling";
import { queryKeys, shouldRetryQuery } from "@/shared/queryKeys";
import type {
  AdjustBalanceRequest,
  AdminTenantsResponse,
  AdminUserDto,
  CreateInvitesRequest,
  CreateRedemptionsRequest,
  InviteCodeDto,
  RedemptionCodeDto,
  ResetTenantPasswordRequest,
  ResetTenantPasswordResponse,
  RevokeInviteResponse,
  RevokeRedemptionResponse,
  UpdateUserStatusRequest,
  UserStatus,
} from "@/shared/types";

import type {
  TenantStatusFilter,
  VoucherKind,
  VoucherStatusFilter,
} from "./tenantModel";

/* ---------- 视图外轻量筛选状态保活（切页保留，切换会话用户自动重置） ---------- */

interface TenantsViewUiState {
  ownerUserId: string | null;
  searchQuery: string;
  tenantStatusFilter: TenantStatusFilter;
  voucherKind: VoucherKind;
  voucherStatusFilter: VoucherStatusFilter;
}

const DEFAULT_UI_STATE: TenantsViewUiState = {
  ownerUserId: null,
  searchQuery: "",
  tenantStatusFilter: "all",
  voucherKind: "redemption",
  voucherStatusFilter: "all",
};

let currentUiState: TenantsViewUiState = { ...DEFAULT_UI_STATE };
const uiListeners = new Set<() => void>();

function emitUiState() {
  for (const listener of uiListeners) {
    listener();
  }
}

function subscribeUiState(listener: () => void): () => void {
  uiListeners.add(listener);
  return () => {
    uiListeners.delete(listener);
  };
}

export function useTenantsFilterState(sessionUserId: string | undefined) {
  const snapshot = useSyncExternalStore(
    subscribeUiState,
    () => currentUiState,
    () => DEFAULT_UI_STATE,
  );

  const normalizedOwner = sessionUserId ?? null;
  const effective: TenantsViewUiState =
    snapshot.ownerUserId === normalizedOwner
      ? snapshot
      : { ...DEFAULT_UI_STATE, ownerUserId: normalizedOwner };

  const update = useCallback(
    (patch: Partial<Omit<TenantsViewUiState, "ownerUserId">>) => {
      const base =
        currentUiState.ownerUserId === normalizedOwner
          ? currentUiState
          : { ...DEFAULT_UI_STATE, ownerUserId: normalizedOwner };
      currentUiState = { ...base, ...patch, ownerUserId: normalizedOwner };
      emitUiState();
    },
    [normalizedOwner],
  );

  const resetTenantFilters = useCallback(() => {
    update({ searchQuery: "", tenantStatusFilter: "all" });
  }, [update]);

  return {
    searchQuery: effective.searchQuery,
    tenantStatusFilter: effective.tenantStatusFilter,
    voucherKind: effective.voucherKind,
    voucherStatusFilter: effective.voucherStatusFilter,
    setSearchQuery: (q: string) => update({ searchQuery: q }),
    setTenantStatusFilter: (f: TenantStatusFilter) => update({ tenantStatusFilter: f }),
    setVoucherKind: (k: VoucherKind) => update({ voucherKind: k }),
    setVoucherStatusFilter: (f: VoucherStatusFilter) => update({ voucherStatusFilter: f }),
    resetTenantFilters,
  };
}

/* ---------- Slice 2 管理端租户与券码 REST 客户端 ---------- */

export function fetchAdminTenants(signal?: AbortSignal): Promise<AdminTenantsResponse> {
  return apiRequest<AdminTenantsResponse>("/admin/tenants", { signal });
}

export function adjustTenantBalanceApi(
  userId: string,
  payload: AdjustBalanceRequest,
): Promise<{ serverNowMs: number; user: AdminUserDto }> {
  return apiRequest<{ serverNowMs: number; user: AdminUserDto }>(
    `/admin/tenants/users/${encodeURIComponent(userId)}/adjust-balance`,
    { method: "POST", body: payload },
  );
}

export function updateTenantStatusApi(
  userId: string,
  payload: UpdateUserStatusRequest,
): Promise<{ serverNowMs: number; user: AdminUserDto }> {
  return apiRequest<{ serverNowMs: number; user: AdminUserDto }>(
    `/admin/tenants/users/${encodeURIComponent(userId)}/status`,
    { method: "PATCH", body: payload },
  );
}

export function issueInviteCodesApi(
  payload: CreateInvitesRequest,
): Promise<{ serverNowMs: number; codes: InviteCodeDto[] }> {
  return apiRequest<{ serverNowMs: number; codes: InviteCodeDto[] }>("/admin/codes/invites", {
    method: "POST",
    body: payload,
  });
}

export function issueRedemptionCodesApi(
  payload: CreateRedemptionsRequest,
): Promise<{ serverNowMs: number; codes: RedemptionCodeDto[] }> {
  return apiRequest<{ serverNowMs: number; codes: RedemptionCodeDto[] }>(
    "/admin/codes/redemptions",
    { method: "POST", body: payload },
  );
}

export function resetTenantPasswordApi(
  userId: string,
  payload: ResetTenantPasswordRequest,
): Promise<ResetTenantPasswordResponse> {
  return apiRequest<ResetTenantPasswordResponse>(
    `/admin/tenants/users/${encodeURIComponent(userId)}/reset-password`,
    { method: "POST", body: payload },
  );
}

export function revokeInviteCodeApi(code: string): Promise<RevokeInviteResponse> {
  return apiRequest<RevokeInviteResponse>(
    `/admin/codes/invites/${encodeURIComponent(code)}/revoke`,
    { method: "POST" },
  );
}

export function revokeRedemptionCodeApi(code: string): Promise<RevokeRedemptionResponse> {
  return apiRequest<RevokeRedemptionResponse>(
    `/admin/codes/redemptions/${encodeURIComponent(code)}/revoke`,
    { method: "POST" },
  );
}

const TENANT_STATUS_MUTATION_KEY = ["admin", "tenants", "toggle-status"] as const;

export function adminTenantsQueryOptions(pollSec: PollIntervalSec, queryClient?: ReturnType<typeof useQueryClient>) {
  return queryOptions({
    queryKey: queryKeys.adminTenants,
    queryFn: async ({ signal }) => {
      const fresh = await fetchAdminTenants(signal);
      if (!queryClient) return fresh;
      const cached = queryClient.getQueryData<AdminTenantsResponse>(queryKeys.adminTenants);
      if (!cached) return fresh;
      const pendingIds = new Set<string>();
      for (const m of queryClient.getMutationCache().findAll({
        mutationKey: TENANT_STATUS_MUTATION_KEY,
        status: "pending",
      })) {
        const vars = m.state.variables as { userId?: string } | undefined;
        if (vars?.userId) pendingIds.add(vars.userId);
      }
      if (pendingIds.size === 0) return fresh;
      const prevById = new Map(cached.users.map((u) => [u.id, u]));
      return {
        ...fresh,
        users: fresh.users.map((u) => {
          const prev = prevById.get(u.id);
          return prev && pendingIds.has(u.id) ? { ...u, status: prev.status } : u;
        }),
      };
    },
    refetchInterval: toRefetchInterval(pollSec),
    refetchIntervalInBackground: false,
    refetchOnWindowFocus: false,
    retry: shouldRetryQuery,
  });
}

export function useAdminTenantsQuery() {
  const queryClient = useQueryClient();
  const { pollSec } = usePollInterval();
  return useQuery(adminTenantsQueryOptions(pollSec, queryClient));
}

/**
 * 按用户 ID 独立 pending 切换租户启用/停用状态（L1 架构铁律 3：单行忙碌绝不锁整表，单条粒度回滚 + 防在途轮询冲回）。
 */
export function useToggleTenantStatus() {
  const queryClient = useQueryClient();
  const [pendingUserIds, setPendingUserIds] = useState<ReadonlySet<string>>(() => new Set());

  const mutation = useMutation({
    mutationKey: TENANT_STATUS_MUTATION_KEY,
    mutationFn: ({ userId, nextStatus }: { userId: string; nextStatus: UserStatus }) =>
      updateTenantStatusApi(userId, { status: nextStatus }),
    onMutate: async ({ userId, nextStatus }) => {
      await queryClient.cancelQueries({ queryKey: queryKeys.adminTenants });
      const previous = queryClient.getQueryData<AdminTenantsResponse>(queryKeys.adminTenants);
      const prevStatus = previous?.users.find((u) => u.id === userId)?.status;
      if (previous) {
        queryClient.setQueryData<AdminTenantsResponse>(queryKeys.adminTenants, {
          ...previous,
          users: previous.users.map((u) =>
            u.id === userId ? { ...u, status: nextStatus } : u,
          ),
        });
      }
      return { prevStatus };
    },
    onSuccess: (res, vars) => {
      queryClient.setQueryData<AdminTenantsResponse>(queryKeys.adminTenants, (curr) =>
        curr
          ? {
              ...curr,
              serverNowMs: res.serverNowMs,
              users: curr.users.map((u) => (u.id === vars.userId ? res.user : u)),
            }
          : curr,
      );
    },
    onError: (_err, vars, ctx) => {
      if (ctx?.prevStatus !== undefined) {
        queryClient.setQueryData<AdminTenantsResponse>(queryKeys.adminTenants, (curr) =>
          curr
            ? {
                ...curr,
                users: curr.users.map((u) =>
                  u.id === vars.userId ? { ...u, status: ctx.prevStatus! } : u,
                ),
              }
            : curr,
        );
      }
    },
    onSettled: () => {
      if (queryClient.isMutating({ mutationKey: TENANT_STATUS_MUTATION_KEY }) <= 1) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.adminTenants });
      }
    },
  });

  const toggleStatus = useCallback(
    async (userId: string, nextStatus: UserStatus): Promise<AdminUserDto> => {
      setPendingUserIds((prev) => {
        const next = new Set(prev);
        next.add(userId);
        return next;
      });
      try {
        const res = await mutation.mutateAsync({ userId, nextStatus });
        return res.user;
      } finally {
        setPendingUserIds((prev) => {
          const next = new Set(prev);
          next.delete(userId);
          return next;
        });
      }
    },
    [mutation],
  );

  return { pendingUserIds, toggleStatus };
}

export function useAdjustTenantBalanceMutation(currentAdminId: string | undefined) {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (params: { userId: string; deltaNanoUsd: number; note: string }) =>
      adjustTenantBalanceApi(params.userId, {
        deltaNanoUsd: params.deltaNanoUsd,
        note: params.note,
      }),
    onSuccess: (res, variables) => {
      queryClient.setQueryData<AdminTenantsResponse>(queryKeys.adminTenants, (prev) =>
        prev
          ? {
              ...prev,
              serverNowMs: res.serverNowMs,
              users: prev.users.map((u) => (u.id === variables.userId ? res.user : u)),
            }
          : prev,
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminTenants });

      if (currentAdminId && variables.userId === currentAdminId) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
        void queryClient.invalidateQueries({ queryKey: queryKeys.walletOverview });
      }
    },
  });
}

export function useIssueInviteCodesMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (payload: CreateInvitesRequest) => issueInviteCodesApi(payload),
    onSuccess: (res) => {
      queryClient.setQueryData<AdminTenantsResponse>(queryKeys.adminTenants, (prev) => {
        if (!prev) return prev;
        const newSet = new Set(res.codes.map((c) => c.code));
        return {
          ...prev,
          serverNowMs: res.serverNowMs,
          inviteCodes: [
            ...res.codes,
            ...prev.inviteCodes.filter((existing) => !newSet.has(existing.code)),
          ],
        };
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminTenants });
    },
  });
}

export function useIssueRedemptionCodesMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (payload: CreateRedemptionsRequest) => issueRedemptionCodesApi(payload),
    onSuccess: (res) => {
      queryClient.setQueryData<AdminTenantsResponse>(queryKeys.adminTenants, (prev) => {
        if (!prev) return prev;
        const newSet = new Set(res.codes.map((c) => c.code));
        return {
          ...prev,
          serverNowMs: res.serverNowMs,
          redemptionCodes: [
            ...res.codes,
            ...prev.redemptionCodes.filter((existing) => !newSet.has(existing.code)),
          ],
        };
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminTenants });
    },
  });
}

export function useResetTenantPasswordMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (params: { userId: string; newPassword: string }) =>
      resetTenantPasswordApi(params.userId, { newPassword: params.newPassword }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminTenants });
    },
  });
}

export function useRevokeVoucherCode() {
  const queryClient = useQueryClient();
  const [pendingCodes, setPendingCodes] = useState<ReadonlySet<string>>(() => new Set());

  const revokeInvite = useCallback(
    async (code: string): Promise<InviteCodeDto> => {
      setPendingCodes((prev) => new Set(prev).add(`invite:${code}`));
      try {
        const res = await revokeInviteCodeApi(code);
        queryClient.setQueryData<AdminTenantsResponse>(queryKeys.adminTenants, (curr) =>
          curr
            ? {
                ...curr,
                serverNowMs: res.serverNowMs,
                inviteCodes: curr.inviteCodes.map((c) => (c.code === res.code.code ? res.code : c)),
              }
            : curr,
        );
        void queryClient.invalidateQueries({ queryKey: queryKeys.adminTenants });
        return res.code;
      } finally {
        setPendingCodes((prev) => {
          const next = new Set(prev);
          next.delete(`invite:${code}`);
          return next;
        });
      }
    },
    [queryClient],
  );

  const revokeRedemption = useCallback(
    async (code: string): Promise<RedemptionCodeDto> => {
      setPendingCodes((prev) => new Set(prev).add(`redemption:${code}`));
      try {
        const res = await revokeRedemptionCodeApi(code);
        queryClient.setQueryData<AdminTenantsResponse>(queryKeys.adminTenants, (curr) =>
          curr
            ? {
                ...curr,
                serverNowMs: res.serverNowMs,
                redemptionCodes: curr.redemptionCodes.map((c) =>
                  c.code === res.code.code ? res.code : c,
                ),
              }
            : curr,
        );
        void queryClient.invalidateQueries({ queryKey: queryKeys.adminTenants });
        return res.code;
      } finally {
        setPendingCodes((prev) => {
          const next = new Set(prev);
          next.delete(`redemption:${code}`);
          return next;
        });
      }
    },
    [queryClient],
  );

  return { pendingCodes, revokeInvite, revokeRedemption };
}
