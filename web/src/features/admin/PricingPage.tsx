import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  CoinsIcon,
  PencilIcon,
  PlusIcon,
  RefreshCwIcon,
  ShieldAlertIcon,
  Trash2Icon,
  TriangleAlertIcon,
  WifiOffIcon,
} from "lucide-react";
import { useMemo, useState } from "react";
import { toast } from "sonner";

import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogMedia,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Badge } from "@/components/ui/badge";
import { Button, IconAction } from "@/components/ui/button";
import { SearchInput } from "@/components/ui/input";
import { Panel } from "@/components/ui/panel";
import { Skeleton, useDelayedFlag } from "@/components/ui/skeleton";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { formatInteger, formatRelativeAge } from "@/shared/format";
import { useCoarseNowMs, usePollInterval } from "@/shared/polling";
import { queryKeys } from "@/shared/queryKeys";
import type { ListPricingsResponse, ModelPricingDto } from "@/shared/types";

import { AdminRoleGuard } from "./AdminRoleGuard";
import {
  filterPricings,
  formatPricePer1mUsd,
  type PricingStatusFilter,
  summarizePricings,
} from "./pricing/model";
import { type PricingDialogMode, PricingFormDialog } from "./pricing/PricingFormDialog";
import {
  adminPricingsQueryOptions,
  deleteAdminPricing,
  formatPricingApiError,
  usePendingPricingToggleIds,
  useTogglePricingMutation,
} from "./pricing/queries";

function PricingTableSkeleton() {
  return (
    <div data-skeleton="" role="status" aria-label="正在加载模型定价目录" className="surface p-5 sm:p-6">
      <div className="flex flex-col gap-3">
        {Array.from({ length: 4 }, (_, idx) => (
          <Skeleton key={idx} className="h-12 w-full" />
        ))}
      </div>
      <span className="sr-only">正在加载模型定价目录…</span>
    </div>
  );
}

const EMPTY_PRICINGS: ModelPricingDto[] = [];

function PricingWorkspace() {
  const queryClient = useQueryClient();
  const { pollSec } = usePollInterval();
  const coarseNowMs = useCoarseNowMs();

  const pricingsQuery = useQuery(adminPricingsQueryOptions(pollSec, queryClient));
  const togglePricingMutation = useTogglePricingMutation();
  const pendingToggleIds = usePendingPricingToggleIds();

  // 搜索词（保留尾随空格）与启停状态筛选
  const [searchQuery, setSearchQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<PricingStatusFilter>("all");

  // L1 浮层退场保活：新建/编辑弹窗与删除确认框均将 open 与快照目标分离
  const [dialogOpen, setDialogOpen] = useState(false);
  const [dialogMode, setDialogMode] = useState<PricingDialogMode>("create");
  const [editingPricing, setEditingPricing] = useState<ModelPricingDto | null>(null);

  const [deleteOpen, setDeleteOpen] = useState(false);
  const [deletingTarget, setDeletingTarget] = useState<ModelPricingDto | null>(null);
  const [isDeleting, setIsDeleting] = useState(false);

  const isInitialPending = pricingsQuery.data === undefined && pricingsQuery.isPending;
  const showDelayedSkeleton = useDelayedFlag(isInitialPending, 150);

  const pricings = pricingsQuery.data?.pricings ?? EMPTY_PRICINGS;
  const summary = summarizePricings(pricings);
  const filteredPricings = filterPricings(pricings, {
    query: searchQuery,
    status: statusFilter,
  });

  const existingModelIds = useMemo(
    () => new Set(pricings.map((p) => p.modelId)),
    [pricings],
  );

  const openCreateDialog = () => {
    setDialogMode("create");
    setDialogOpen(true);
  };

  const openEditDialog = (item: ModelPricingDto) => {
    setDialogMode("edit");
    setEditingPricing(item);
    setDialogOpen(true);
  };

  const handleConfirmDelete = async () => {
    if (!deletingTarget || isDeleting) return;
    setIsDeleting(true);
    try {
      await deleteAdminPricing(deletingTarget.modelId);
      queryClient.setQueryData<ListPricingsResponse>(queryKeys.adminPricings, (old) =>
        old
          ? {
              ...old,
              pricings: old.pricings.filter((p) => p.modelId !== deletingTarget.modelId),
            }
          : old,
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminPricings });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });

      setDeleteOpen(false);
      toast.success(`已删除模型定价「${deletingTarget.modelId}」`);
    } catch (err) {
      toast.error(formatPricingApiError(err, "删除模型定价失败"));
    } finally {
      setIsDeleting(false);
    }
  };

  return (
    <div className="flex flex-col gap-5">
        {/* 顶部概览与全屏唯一落日渐变主按钮 CTA */}
        <Panel
          eyebrow="MODEL PRICING CATALOG"
          title="逻辑模型定价目录"
          description="维护 /v1/models 暴露的模型清单与每百万输入/输出 Token 定点纳美元单价。"
          action={
            <Button variant="cta" size="sm" onClick={openCreateDialog}>
              <PlusIcon className="size-4" />
              <span>新增模型定价</span>
            </Button>
          }
          bodyClassName="gap-4"
        >
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex flex-wrap items-center gap-2">
              <Badge variant={summary.enabled > 0 ? "ok" : "neutral"} dot>
                已启用 {formatInteger(summary.enabled)} 项
              </Badge>
              <Badge variant="neutral">总计 {formatInteger(summary.total)} 项</Badge>
            </div>

            <div className="flex w-full flex-wrap items-center gap-2.5 lg:w-auto">
              <SearchInput
                data-search-input=""
                aria-label="按模型标识或显示名称搜索"
                value={searchQuery}
                onSearchChange={setSearchQuery}
                placeholder="搜索模型 ID 或名称…"
                className="w-full sm:w-64"
              />

              <ToggleGroup
                type="single"
                size="sm"
                aria-label="模型启用状态筛选"
                value={statusFilter}
                onValueChange={(val) => {
                  if (val) setStatusFilter(val as PricingStatusFilter);
                }}
              >
                <ToggleGroupItem value="all" count={summary.total}>
                  全部
                </ToggleGroupItem>
                <ToggleGroupItem value="enabled" count={summary.enabled}>
                  已启用
                </ToggleGroupItem>
                <ToggleGroupItem value="disabled" count={summary.disabled}>
                  已停用
                </ToggleGroupItem>
              </ToggleGroup>
            </div>
          </div>
        </Panel>

        {/* 有缓存但后台轮询报错：保留现有表格，显示非阻塞提示 */}
        {pricingsQuery.data !== undefined && pricingsQuery.isError && (
          <div
            role="status"
            className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-warn-soft px-4 py-3 text-xs"
          >
            <div className="flex items-center gap-2">
              <TriangleAlertIcon className="size-4 shrink-0 text-warn" aria-hidden="true" />
              <span className="font-medium text-warn">后台定价目录同步暂不可达</span>
              <span className="text-ink-2">
                {formatPricingApiError(pricingsQuery.error, "当前展示本地最新缓存数据")}
              </span>
            </div>
            <Button
              variant="outline"
              size="xs"
              loading={pricingsQuery.isFetching}
              onClick={() => void pricingsQuery.refetch()}
            >
              <RefreshCwIcon className="size-3" />
              <span>立即重试</span>
            </Button>
          </div>
        )}

        {/* 四态渲染 */}
        {isInitialPending ? (
          showDelayedSkeleton ? (
            <PricingTableSkeleton />
          ) : null
        ) : pricingsQuery.data === undefined && pricingsQuery.isError ? (
          <Panel
            eyebrow="LOAD FAILED"
            title="无法加载模型定价目录"
            description="首次获取模型单价列表未成功，请检查网络连接后重试。"
            bodyClassName="gap-4"
          >
            <div
              role="alert"
              className="flex items-start gap-2.5 rounded-lg bg-sunken p-3.5 text-xs text-ink-2"
            >
              <WifiOffIcon className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden="true" />
              <span>{formatPricingApiError(pricingsQuery.error, "网关接口暂不可达")}</span>
            </div>
            <div className="flex justify-end">
              <Button
                variant="outline"
                size="sm"
                loading={pricingsQuery.isFetching}
                onClick={() => void pricingsQuery.refetch()}
              >
                <RefreshCwIcon className="size-3.5" />
                <span>重试加载</span>
              </Button>
            </div>
          </Panel>
        ) : pricings.length === 0 ? (
          <Panel bodyClassName="items-center justify-center gap-3 py-14 text-center">
            <CoinsIcon className="size-7 text-muted-foreground" aria-hidden="true" />
            <div className="space-y-1">
              <h2 className="text-base font-semibold text-foreground">定价目录为空</h2>
              <p className="max-w-md text-xs text-muted-foreground">
                点击右上角「新增模型定价」登记首个逻辑模型与每百万 Token 纳美元费率。
              </p>
            </div>
          </Panel>
        ) : filteredPricings.length === 0 ? (
          <Panel bodyClassName="items-center justify-center gap-3 py-12 text-center">
            <p className="text-sm font-medium text-foreground">未找到匹配的模型定价条目</p>
            <p className="text-xs text-muted-foreground">
              尝试清空搜索词或切换状态筛选查看全部 {formatInteger(pricings.length)} 个逻辑模型。
            </p>
            <Button
              variant="outline"
              size="sm"
              onClick={() => {
                setSearchQuery("");
                setStatusFilter("all");
              }}
            >
              清除筛选条件
            </Button>
          </Panel>
        ) : (
          <Panel bodyClassName="gap-4">
            <div className="-mx-5 overflow-x-auto sm:-mx-6">
              <table className="w-full min-w-[720px] border-collapse text-left text-sm">
                <thead>
                  <tr className="sticky top-0 z-10 bg-card text-xs font-medium text-muted-foreground shadow-[inset_0_-1px_0_var(--border)]">
                    <th scope="col" className="py-2.5 pr-3 pl-5 sm:pl-6">
                      逻辑模型 (modelId)
                    </th>
                    <th scope="col" className="px-3 py-2.5">
                      显示名称
                    </th>
                    <th scope="col" className="px-3 py-2.5 text-right">
                      输入单价 (/ 1M)
                    </th>
                    <th scope="col" className="px-3 py-2.5 text-right">
                      缓存命中 (/ 1M)
                    </th>
                    <th scope="col" className="px-3 py-2.5 text-right">
                      输出单价 (/ 1M)
                    </th>
                    <th scope="col" className="px-3 py-2.5">
                      最近更新
                    </th>
                    <th scope="col" className="px-3 py-2.5">
                      启用状态
                    </th>
                    <th scope="col" className="py-2.5 pr-5 pl-3 text-right sm:pr-6">
                      操作
                    </th>
                  </tr>
                </thead>
                <tbody className="divide-y">
                  {filteredPricings.map((item) => {
                    const isPendingToggle = pendingToggleIds.has(item.modelId);

                    return (
                      <tr
                        key={item.modelId}
                        className="transition-colors hover:bg-accent/50"
                      >
                        <td className="py-3.5 pr-3 pl-5 sm:pl-6">
                          <code className="rounded bg-sunken px-2 py-0.5 font-mono text-xs font-medium text-foreground">
                            {item.modelId}
                          </code>
                        </td>

                        <td className="px-3 py-3.5 font-medium text-foreground">
                          {item.displayName}
                        </td>

                        <td className="px-3 py-3.5 text-right">
                          <div className="font-mono text-sm font-semibold tabular-nums text-foreground">
                            {formatPricePer1mUsd(item.inputNanoPer1m)}
                          </div>
                          <div className="font-mono text-xs tabular-nums text-muted-foreground">
                            {formatInteger(item.inputNanoPer1m)} nano
                          </div>
                        </td>

                        <td className="px-3 py-3.5 text-right">
                          {item.cachedInputNanoPer1m !== null ? (
                            <>
                              <div className="font-mono text-sm font-semibold tabular-nums text-foreground">
                                {formatPricePer1mUsd(item.cachedInputNanoPer1m)}
                              </div>
                              <div className="font-mono text-xs tabular-nums text-muted-foreground">
                                {formatInteger(item.cachedInputNanoPer1m)} nano
                              </div>
                            </>
                          ) : (
                            <span className="font-mono text-sm text-muted-foreground">—</span>
                          )}
                        </td>

                        <td className="px-3 py-3.5 text-right">
                          <div className="font-mono text-sm font-semibold tabular-nums text-foreground">
                            {formatPricePer1mUsd(item.outputNanoPer1m)}
                          </div>
                          <div className="font-mono text-xs tabular-nums text-muted-foreground">
                            {formatInteger(item.outputNanoPer1m)} nano
                          </div>
                        </td>

                        <td className="px-3 py-3.5 text-xs tabular-nums text-muted-foreground">
                          {formatRelativeAge(item.updatedAtMs, coarseNowMs)}
                        </td>

                        <td className="px-3 py-3.5">
                          <div className="flex items-center gap-2">
                            <Switch
                              size="sm"
                              checked={item.enabled}
                              disabled={isPendingToggle}
                              aria-label={`启用模型 ${item.modelId}`}
                              onCheckedChange={(checked) =>
                                togglePricingMutation.mutate({
                                  pricing: item,
                                  enabled: checked,
                                })
                              }
                            />
                            <Badge variant={item.enabled ? "ok" : "neutral"} dot>
                              {item.enabled ? "已启用" : "已停用"}
                            </Badge>
                          </div>
                        </td>

                        <td className="py-3.5 pr-5 pl-3 text-right sm:pr-6">
                          <div className="inline-flex items-center justify-end gap-1">
                            <IconAction
                              label={`编辑模型 ${item.modelId}`}
                              reasonWhenDisabled="当前模型正在同步启用状态，请稍候"
                              disabled={isPendingToggle}
                              size="icon-sm"
                              onClick={() => openEditDialog(item)}
                            >
                              <PencilIcon />
                            </IconAction>

                            <IconAction
                              label={`删除模型 ${item.modelId}`}
                              reasonWhenDisabled="当前模型正在同步启用状态，请稍候"
                              disabled={isPendingToggle}
                              variant="destructive-soft"
                              size="icon-sm"
                              onClick={() => {
                                setDeletingTarget(item);
                                setDeleteOpen(true);
                              }}
                            >
                              <Trash2Icon />
                            </IconAction>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>

            <div className="rounded-lg bg-sunken px-3.5 py-2.5 text-xs text-muted-foreground">
              定点结算契约：单次非零 Token 消耗按{" "}
              <code className="font-mono text-ink-2">
                ceil(tokens × nanoPer1M / 1,000,000)
              </code>{" "}
              向上取整扣减，付费模型单次最低扣减 <code className="font-mono text-ink-2">1 nano-USD</code>。
            </div>
          </Panel>
        )}

        {/* 新增 / 编辑模型定价弹窗（退场保活） */}
        <PricingFormDialog
          open={dialogOpen}
          mode={dialogMode}
          targetPricing={editingPricing}
          existingModelIds={existingModelIds}
          onOpenChange={setDialogOpen}
        />

        {/* 删除模型定价危险确认框（退场保活 + 提交锁定 + 零品牌主色按钮） */}
        <AlertDialog
          open={deleteOpen}
          onOpenChange={(next) => {
            if (!isDeleting) setDeleteOpen(next);
          }}
        >
          <AlertDialogContent lockClose={isDeleting}>
            <AlertDialogHeader>
              <AlertDialogMedia>
                <ShieldAlertIcon />
              </AlertDialogMedia>
              <AlertDialogTitle>确认删除模型定价？</AlertDialogTitle>
              <AlertDialogDescription>
                将从目录移除逻辑模型「{deletingTarget?.displayName ?? "—"}」（
                <code className="font-mono">{deletingTarget?.modelId ?? "—"}</code>
                ）。删除后网关将拒绝针对该模型的下游调用请求，此操作不可撤销。
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel disabled={isDeleting}>取消</AlertDialogCancel>
              <AlertDialogAction
                loading={isDeleting}
                onClick={(e) => {
                  e.preventDefault();
                  void handleConfirmDelete();
                }}
              >
                {isDeleting ? "正在删除…" : "确认删除模型"}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </div>
  );
}

export function PricingPage() {
  return (
    <AdminRoleGuard>
      <PricingWorkspace />
    </AdminRoleGuard>
  );
}
