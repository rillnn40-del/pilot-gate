import { useQuery } from "@tanstack/react-query";
import { RefreshCwIcon, TriangleAlertIcon } from "lucide-react";
import { useState } from "react";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Reveal, Stagger } from "@/components/ui/motion";
import { Panel } from "@/components/ui/panel";
import { ApiClientError } from "@/shared/api";
import {
  formatInteger,
  formatNanoUsd,
  getCalibratedNowMs,
} from "@/shared/format";
import { useCoarseNowMs, usePollInterval } from "@/shared/polling";
import { bootstrapQueryOptions } from "@/shared/queryKeys";
import type { AdminUserDto } from "@/shared/types";

import { AdminRoleGuard } from "./AdminRoleGuard";
import { AdjustBalanceDialog } from "./tenants/AdjustBalanceDialog";
import { ResetTenantPasswordDialog } from "./tenants/ResetTenantPasswordDialog";
import {
  resolveInviteLifecycle,
  resolveRedemptionLifecycle,
} from "./tenants/tenantModel";
import { TenantTablePanel } from "./tenants/TenantTablePanel";
import {
  useAdminTenantsQuery,
  useTenantsFilterState,
  useToggleTenantStatus,
} from "./tenants/useAdminTenants";
import { VoucherGovernanceSection } from "./tenants/VoucherGovernanceSection";

function TenantsGovernanceWorkspace() {
  const { pollSec } = usePollInterval();
  const { data: boot } = useQuery(bootstrapQueryOptions(pollSec));
  const tenantsQuery = useAdminTenantsQuery();
  const { pendingUserIds, toggleStatus } = useToggleTenantStatus();
  const coarseNowMs = useCoarseNowMs();
  const calibratedNowMs = getCalibratedNowMs(coarseNowMs);

  const currentAdminId = boot?.session.userId;
  const filterState = useTenantsFilterState(currentAdminId);

  /**
   * 浮层退场保活（L1 架构铁律 2）：
   * open 与 targetSnapshot 分离存储，关闭弹窗仅将 adjustOpen 置 false，200ms 退场动画绝不闪空。
   */
  const [adjustOpen, setAdjustOpen] = useState(false);
  const [adjustTargetSnapshot, setAdjustTargetSnapshot] = useState<AdminUserDto | null>(null);
  const [adjustOpenNonce, setAdjustOpenNonce] = useState(0);

  const [resetPwOpen, setResetPwOpen] = useState(false);
  const [resetPwTargetSnapshot, setResetPwTargetSnapshot] = useState<AdminUserDto | null>(null);
  const [resetPwOpenNonce, setResetPwOpenNonce] = useState(0);

  const data = tenantsQuery.data;
  const liveTarget =
    adjustTargetSnapshot && data
      ? (data.users.find((u) => u.id === adjustTargetSnapshot.id) ?? adjustTargetSnapshot)
      : adjustTargetSnapshot;
  const liveResetTarget =
    resetPwTargetSnapshot && data
      ? (data.users.find((u) => u.id === resetPwTargetSnapshot.id) ?? resetPwTargetSnapshot)
      : resetPwTargetSnapshot;

  const handleOpenAdjust = (user: AdminUserDto) => {
    setAdjustTargetSnapshot(user);
    setAdjustOpenNonce((n) => n + 1);
    setAdjustOpen(true);
  };

  const handleOpenResetPw = (user: AdminUserDto) => {
    setResetPwTargetSnapshot(user);
    setResetPwOpenNonce((n) => n + 1);
    setResetPwOpen(true);
  };

  const users = data?.users;
  const inviteCodes = data?.inviteCodes;
  const redemptionCodes = data?.redemptionCodes;
  const summary = data?.summary;

  const totalUsersCount = summary?.totalUsers ?? (users ? users.length : null);
  const activeUsersCount =
    summary?.activeUsers ?? (users ? users.filter((u) => u.status === "active").length : null);
  const totalInvitesCount = summary?.totalInvites ?? (inviteCodes ? inviteCodes.length : null);
  const availableInvitesCount =
    summary?.unusedInvites ??
    (inviteCodes
      ? inviteCodes.filter((c) => resolveInviteLifecycle(c, calibratedNowMs) === "unused").length
      : null);
  const totalRedemptionsCount =
    summary?.totalRedemptions ?? (redemptionCodes ? redemptionCodes.length : null);
  const unredeemedTotalNanoUsd =
    summary?.unredeemedTotalNanoUsd ??
    (redemptionCodes
      ? Number(
          redemptionCodes
            .filter((c) => resolveRedemptionLifecycle(c, calibratedNowMs) === "unused")
            .reduce((acc, c) => acc + BigInt(Math.trunc(c.amountNanoUsd)), 0n),
        )
      : null);

  const syncErrorMsg =
    tenantsQuery.error instanceof ApiClientError
      ? `${tenantsQuery.error.message} (${tenantsQuery.error.code})`
      : "租户与券码列表拉取失败，请稍后重试。";

  return (
    <>
      <Stagger className="flex flex-col gap-4">
        {tenantsQuery.isError && (
          <div
            role="status"
            className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-warn-soft px-4 py-3 text-sm"
          >
            <div className="flex min-w-0 items-center gap-2.5">
              <TriangleAlertIcon className="size-4 shrink-0 text-warn" aria-hidden="true" />
              <span className="font-medium text-warn">租户治理数据同步受阻</span>
              <span className="min-w-0 truncate text-ink-2">{syncErrorMsg}</span>
            </div>
            <Button
              type="button"
              variant="outline"
              size="xs"
              loading={tenantsQuery.isFetching}
              onClick={() => void tenantsQuery.refetch()}
            >
              <RefreshCwIcon />
              <span>立即重试</span>
            </Button>
          </div>
        )}

        {/* 顶部治理态势 3 列紧凑指标卡 */}
        <div className="grid gap-4 md:grid-cols-3">
          <Reveal index={0}>
            <Panel
              eyebrow="REGISTERED TENANTS"
              title="活跃租户规模"
              action={
                <Badge variant="ok" dot>
                  在线准入
                </Badge>
              }
              bodyClassName="gap-2"
            >
              <div className="font-mono text-2xl font-semibold tabular-nums text-foreground">
                {activeUsersCount !== null ? formatInteger(activeUsersCount) : "—"}
              </div>
              <p className="mt-auto text-xs text-muted-foreground">
                注册总数 {totalUsersCount !== null ? formatInteger(totalUsersCount) : "—"} · 停用即刻吊销管控会话
              </p>
            </Panel>
          </Reveal>

          <Reveal index={1}>
            <Panel
              eyebrow="INVITE STOCK"
              title="可用开户邀请码"
              action={<Badge variant="neutral">一次性核销</Badge>}
              bodyClassName="gap-2"
            >
              <div className="font-mono text-2xl font-semibold tabular-nums text-foreground">
                {availableInvitesCount !== null ? formatInteger(availableInvitesCount) : "—"}
              </div>
              <p className="mt-auto text-xs text-muted-foreground">
                累计签发 {totalInvitesCount !== null ? formatInteger(totalInvitesCount) : "—"} 张
              </p>
            </Panel>
          </Reveal>

          <Reveal index={2}>
            <Panel
              eyebrow="UNREDEEMED POOL"
              title="待核销兑换码面额池"
              action={<Badge variant="neutral">未核销总额</Badge>}
              bodyClassName="gap-2"
            >
              <div className="font-mono text-2xl font-semibold tabular-nums text-foreground">
                {formatNanoUsd(unredeemedTotalNanoUsd)}
              </div>
              <p className="mt-auto text-xs text-muted-foreground">
                累计签发兑换码 {totalRedemptionsCount !== null ? formatInteger(totalRedemptionsCount) : "—"} 张
              </p>
            </Panel>
          </Reveal>
        </div>

        {/* 第一主区：租户搜索、状态切换与手动调额入口 */}
        <Reveal index={3}>
          <TenantTablePanel
            users={users}
            serverNowMs={data?.serverNowMs}
            isInitialPending={tenantsQuery.isPending}
            currentAdminUserId={currentAdminId}
            searchQuery={filterState.searchQuery}
            onSearchChange={filterState.setSearchQuery}
            statusFilter={filterState.tenantStatusFilter}
            onStatusFilterChange={filterState.setTenantStatusFilter}
            onResetFilters={filterState.resetTenantFilters}
            pendingStatusUserIds={pendingUserIds}
            onToggleUserStatus={toggleStatus}
            onOpenAdjustDialog={handleOpenAdjust}
            onOpenResetPasswordDialog={handleOpenResetPw}
          />
        </Reveal>

        {/* 第二主区：一次性邀请码 & 面额兑换码批量签发与追踪 */}
        <Reveal index={4}>
          <VoucherGovernanceSection
            inviteCodes={inviteCodes}
            redemptionCodes={redemptionCodes}
            users={users}
            serverNowMs={data?.serverNowMs}
            isInitialPending={tenantsQuery.isPending}
            voucherKind={filterState.voucherKind}
            onVoucherKindChange={filterState.setVoucherKind}
            voucherStatusFilter={filterState.voucherStatusFilter}
            onVoucherStatusFilterChange={filterState.setVoucherStatusFilter}
          />
        </Reveal>
      </Stagger>

      <AdjustBalanceDialog
        open={adjustOpen}
        onOpenChange={setAdjustOpen}
        targetUser={liveTarget}
        openNonce={adjustOpenNonce}
        currentAdminId={currentAdminId}
      />

      <ResetTenantPasswordDialog
        open={resetPwOpen}
        onOpenChange={setResetPwOpen}
        targetUser={liveResetTarget}
        openNonce={resetPwOpenNonce}
      />
    </>
  );
}

export function TenantsPage() {
  return (
    <AdminRoleGuard>
      <TenantsGovernanceWorkspace />
    </AdminRoleGuard>
  );
}
