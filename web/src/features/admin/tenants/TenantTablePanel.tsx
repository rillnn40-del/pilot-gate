import {
  BanIcon,
  CheckCircle2Icon,
  ChevronLeftIcon,
  ChevronRightIcon,
  KeyRoundIcon,
  SlidersHorizontalIcon,
  UsersIcon,
} from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";

import { ToneAvatar } from "@/components/ui/avatar";
import { Badge } from "@/components/ui/badge";
import { Button, IconAction } from "@/components/ui/button";
import { SearchInput } from "@/components/ui/input";
import { Panel } from "@/components/ui/panel";
import { Skeleton, useDelayedFlag } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { ApiClientError } from "@/shared/api";
import {
  formatInteger,
  formatNanoUsd,
  formatRelativeAge,
  formatTimestamp,
} from "@/shared/format";
import { useCoarseNowMs } from "@/shared/polling";
import type { AdminUserDto, UserStatus } from "@/shared/types";

import { filterTenants, paginateItems, type TenantStatusFilter } from "./tenantModel";

export interface TenantTablePanelProps {
  users: readonly AdminUserDto[] | undefined;
  serverNowMs: number | undefined;
  isInitialPending: boolean;
  currentAdminUserId: string | undefined;
  searchQuery: string;
  onSearchChange: (q: string) => void;
  statusFilter: TenantStatusFilter;
  onStatusFilterChange: (f: TenantStatusFilter) => void;
  onResetFilters: () => void;
  pendingStatusUserIds: ReadonlySet<string>;
  onToggleUserStatus: (userId: string, nextStatus: UserStatus) => Promise<AdminUserDto>;
  onOpenAdjustDialog: (user: AdminUserDto) => void;
  onOpenResetPasswordDialog: (user: AdminUserDto) => void;
}

export function TenantTablePanel({
  users,
  serverNowMs,
  isInitialPending,
  currentAdminUserId,
  searchQuery,
  onSearchChange,
  statusFilter,
  onStatusFilterChange,
  onResetFilters,
  pendingStatusUserIds,
  onToggleUserStatus,
  onOpenAdjustDialog,
  onOpenResetPasswordDialog,
}: TenantTablePanelProps) {
  const coarseNowMs = useCoarseNowMs();
  const showSkeleton = useDelayedFlag(isInitialPending && users === undefined, 150);
  const [page, setPage] = useState(1);

  const allUsers = users ?? [];
  const activeCount = allUsers.filter((u) => u.status === "active").length;
  const disabledCount = allUsers.filter((u) => u.status === "disabled").length;
  const filtered = filterTenants(allUsers, searchQuery, statusFilter);
  const paged = paginateItems(filtered, page, 20);

  const handleStatusClick = async (user: AdminUserDto) => {
    const nextStatus: UserStatus = user.status === "active" ? "disabled" : "active";
    try {
      const updated = await onToggleUserStatus(user.id, nextStatus);
      toast.success(
        updated.status === "disabled"
          ? `已停用「${updated.displayName}」账号并清理在途会话`
          : `已恢复启用「${updated.displayName}」账号`,
      );
    } catch (err) {
      const msg =
        err instanceof ApiClientError
          ? `${err.message} (${err.code})`
          : "切换账号状态未成功，请稍后重试。";
      toast.error("更新租户状态失败", { description: msg });
    }
  };

  return (
    <Panel
      eyebrow="TENANT ACCOUNTS"
      title="租户账户与准入治理"
      description="检索租户余额、子密钥规模与启停状态；停用账号将立即注销其活跃管控会话并拒绝下游代理调用。"
      action={
        <Badge variant="neutral">
          共 {formatInteger(allUsers.length)} 户 · 活跃 {formatInteger(activeCount)}
        </Badge>
      }
      bodyClassName="gap-4"
    >
      {allUsers.length > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg bg-sunken p-3">
          <SearchInput
            data-search-input=""
            aria-label="按租户邮箱、显示名称或 ID 搜索"
            placeholder="按邮箱、显示名称或用户 ID 搜索（按 / 快捷聚焦）…"
            value={searchQuery}
            onSearchChange={onSearchChange}
            clearLabel="清除租户搜索词"
            className="min-w-52 flex-1"
          />

          <div className="flex flex-wrap items-center gap-3">
            <ToggleGroup
              type="single"
              size="sm"
              value={statusFilter}
              onValueChange={(val) => {
                if (val === "all" || val === "active" || val === "disabled") {
                  onStatusFilterChange(val);
                }
              }}
              aria-label="按租户状态筛选"
            >
              <ToggleGroupItem value="all" count={allUsers.length}>
                全部
              </ToggleGroupItem>
              <ToggleGroupItem value="active" count={activeCount}>
                正常
              </ToggleGroupItem>
              <ToggleGroupItem value="disabled" count={disabledCount}>
                已停用
              </ToggleGroupItem>
            </ToggleGroup>

            <span className="font-mono text-xs tabular-nums text-muted-foreground">
              显示 {formatInteger(filtered.length)} / {formatInteger(allUsers.length)}
            </span>
          </div>
        </div>
      )}

      {users === undefined && isInitialPending ? (
        showSkeleton ? (
          <div className="flex flex-col gap-2">
            <Skeleton className="h-10 w-full" />
            <Skeleton className="h-14 w-full" />
            <Skeleton className="h-14 w-full" />
          </div>
        ) : (
          <div className="min-h-36" aria-hidden="true" />
        )
      ) : allUsers.length === 0 ? (
        <div className="flex flex-col items-center justify-center gap-2 rounded-lg bg-sunken px-6 py-12 text-center">
          <UsersIcon className="size-6 text-muted-foreground" aria-hidden="true" />
          <p className="text-sm font-medium text-foreground">暂无注册租户记录</p>
          <p className="max-w-md text-xs text-muted-foreground">
            在下方签发一次性邀请码并分发给团队成员完成开户后，账户将在此汇总展示。
          </p>
        </div>
      ) : filtered.length === 0 ? (
        <div className="flex flex-col items-center justify-center gap-2.5 rounded-lg bg-sunken px-6 py-10 text-center">
          <p className="text-sm font-medium text-foreground">没有符合筛选条件的租户账户</p>
          <p className="text-xs text-muted-foreground">
            请尝试缩短搜索关键字或切换状态筛选条件。
          </p>
          <Button type="button" variant="outline" size="xs" onClick={onResetFilters}>
            清除筛选
          </Button>
        </div>
      ) : (
        <div className="max-h-[26rem] overflow-auto rounded-lg">
          <table className="w-full min-w-[54rem] border-collapse text-left text-sm">
            <thead className="sticky top-0 z-10 bg-card text-xs font-medium text-muted-foreground shadow-[inset_0_-1px_0_var(--border)]">
              <tr>
                <th scope="col" className="py-2.5 pr-4 pl-3 font-medium">
                  租户身份
                </th>
                <th scope="col" className="px-4 py-2.5 font-medium">
                  角色与状态
                </th>
                <th scope="col" className="px-4 py-2.5 text-right font-medium">
                  可用余额 (USD)
                </th>
                <th scope="col" className="px-4 py-2.5 text-right font-medium">
                  启用子 Key
                </th>
                <th scope="col" className="px-4 py-2.5 font-medium">
                  最近更新
                </th>
                <th scope="col" className="py-2.5 pr-3 pl-4 text-right font-medium">
                  治理操作
                </th>
              </tr>
            </thead>
            <tbody className="divide-y divide-border">
              {paged.slice.map((tenant) => {
                const isSelf = Boolean(currentAdminUserId && tenant.id === currentAdminUserId);
                const isRowPending = pendingStatusUserIds.has(tenant.id);
                const isLowBalance = tenant.balanceNanoUsd <= 0;

                return (
                  <tr
                    key={tenant.id}
                    className="transition-colors hover:bg-accent/50"
                  >
                    <td className="max-w-64 py-3 pr-4 pl-3">
                      <div className="flex min-w-0 items-center gap-2.5">
                        <ToneAvatar name={tenant.displayName} seed={tenant.email} size={32} />
                        <div className="min-w-0">
                          <div className="flex items-center gap-1.5">
                            <span className="truncate font-medium text-foreground">
                              {tenant.displayName}
                            </span>
                            {isSelf && <Badge variant="outline">当前登录</Badge>}
                          </div>
                          <div className="truncate font-mono text-xs text-muted-foreground">
                            {tenant.email}
                          </div>
                        </div>
                      </div>
                    </td>

                    <td className="px-4 py-3 whitespace-nowrap">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Badge variant={tenant.role === "admin" ? "solid" : "neutral"} pixel>
                          {tenant.role === "admin" ? "ADMIN" : "USER"}
                        </Badge>
                        {tenant.status === "active" ? (
                          <Badge variant="ok" dot>
                            正常
                          </Badge>
                        ) : (
                          <Badge variant="err" dot>
                            已停用
                          </Badge>
                        )}
                      </div>
                    </td>

                    <td
                      className={cn(
                        "px-4 py-3 text-right font-mono font-semibold tabular-nums whitespace-nowrap",
                        isLowBalance ? "text-err" : "text-foreground",
                      )}
                    >
                      {formatNanoUsd(tenant.balanceNanoUsd)}
                    </td>

                    <td className="px-4 py-3 text-right font-mono tabular-nums whitespace-nowrap text-ink-2">
                      {formatInteger(tenant.activeKeysCount)}
                    </td>

                    <td className="px-4 py-3 whitespace-nowrap">
                      <div className="font-mono text-xs tabular-nums text-foreground">
                        {formatTimestamp(tenant.updatedAtMs, serverNowMs)}
                      </div>
                      <div className="text-xs tabular-nums text-muted-foreground">
                        {formatRelativeAge(tenant.updatedAtMs, coarseNowMs)}
                      </div>
                    </td>

                    <td className="py-3 pr-3 pl-4 whitespace-nowrap">
                      <div className="flex items-center justify-end gap-2">
                        {isSelf ? (
                          <Tooltip>
                            <TooltipTrigger asChild>
                              <span
                                tabIndex={0}
                                className="inline-flex rounded-md outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                              >
                                <Button
                                  type="button"
                                  variant="outline"
                                  size="xs"
                                  disabled
                                  aria-label="重置密码：请使用左下角修改登录密码入口"
                                >
                                  <KeyRoundIcon />
                                  <span>重置密码</span>
                                </Button>
                              </span>
                            </TooltipTrigger>
                            <TooltipContent>请使用左下角「修改登录密码」入口</TooltipContent>
                          </Tooltip>
                        ) : (
                          <Button
                            type="button"
                            variant="outline"
                            size="xs"
                            onClick={() => onOpenResetPasswordDialog(tenant)}
                          >
                            <KeyRoundIcon />
                            <span>重置密码</span>
                          </Button>
                        )}

                        <Button
                          type="button"
                          variant="outline"
                          size="xs"
                          onClick={() => onOpenAdjustDialog(tenant)}
                        >
                          <SlidersHorizontalIcon />
                          <span>手动调额</span>
                        </Button>

                        {isSelf ? (
                          <div className="inline-flex items-center gap-1.5">
                            <IconAction
                              label="停用账号"
                              reasonWhenDisabled="不可禁用当前登录管理员"
                              disabled
                              variant="outline"
                              size="icon-sm"
                            >
                              <BanIcon className="size-3.5" />
                            </IconAction>
                            <span className="text-xs text-muted-foreground">
                              不可禁用当前登录管理员
                            </span>
                          </div>
                        ) : tenant.status === "active" ? (
                          <Button
                            type="button"
                            variant="destructive-soft"
                            size="xs"
                            loading={isRowPending}
                            onClick={() => void handleStatusClick(tenant)}
                          >
                            <BanIcon />
                            <span>{isRowPending ? "停用中…" : "停用账号"}</span>
                          </Button>
                        ) : (
                          <Button
                            type="button"
                            variant="outline"
                            size="xs"
                            loading={isRowPending}
                            onClick={() => void handleStatusClick(tenant)}
                          >
                            <CheckCircle2Icon className="text-ok" />
                            <span>{isRowPending ? "启用中…" : "恢复启用"}</span>
                          </Button>
                        )}
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {paged.showPagination && (
        <div
          data-testid="tenants-pagination"
          className="flex flex-wrap items-center justify-between gap-2 border-t pt-3 text-xs text-muted-foreground"
        >
          <span className="font-mono tabular-nums">
            第 {formatInteger(paged.page)} / {formatInteger(paged.totalPages)} 页 · 共{" "}
            {formatInteger(paged.totalItems)} 户
          </span>
          <div className="flex items-center gap-1.5">
            <Button
              type="button"
              variant="outline"
              size="xs"
              disabled={paged.page <= 1}
              onClick={() => setPage(paged.page - 1)}
            >
              <ChevronLeftIcon className="size-3" />
              <span>上一页</span>
            </Button>
            <Button
              type="button"
              variant="outline"
              size="xs"
              disabled={paged.page >= paged.totalPages}
              onClick={() => setPage(paged.page + 1)}
            >
              <span>下一页</span>
              <ChevronRightIcon className="size-3" />
            </Button>
          </div>
        </div>
      )}
    </Panel>
  );
}
