import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import {
  ChevronDownIcon,
  RefreshCwIcon,
  RotateCcwIcon,
  ScrollTextIcon,
  SearchXIcon,
  ShieldCheckIcon,
  TerminalIcon,
  TriangleAlertIcon,
} from "lucide-react";
import { useState } from "react";
import { ErrorBoundary } from "react-error-boundary";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { SearchInput } from "@/components/ui/input";
import { Panel } from "@/components/ui/panel";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Skeleton, useDelayedFlag } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { cn } from "@/lib/utils";
import { ApiClientError } from "@/shared/api";
import {
  formatInteger,
  formatLatencyMs,
  formatNanoUsd,
  formatRelativeAge,
  formatTimestamp,
} from "@/shared/format";
import { useCoarseNowMs, usePollInterval } from "@/shared/polling";
import { bootstrapQueryOptions } from "@/shared/queryKeys";
import type { UsageLogDto } from "@/shared/types";

import { LogDetailSheet } from "./LogDetailSheet";
import {
  buildModelFilterOptions,
  computeDurationBarPercent,
  computeMaxVisibleDurationMs,
  hasActiveLogsFilter,
  type LogScopeFilter,
  type LogStatusFilter,
  resolveLogsEmptyKind,
  resolveLogStatusPresentation,
} from "./logsModel";
import { useLogsUrlFilters, usePaginatedLogsQuery } from "./useLogsQuery";

const ALL_MODELS_VALUE = "__all__";

function LogsTableSkeleton() {
  return (
    <div
      data-skeleton=""
      role="status"
      aria-label="正在加载脱敏调用明细日志"
      className="surface flex flex-col gap-3 p-5"
    >
      <Skeleton className="h-8 w-full" />
      {Array.from({ length: 6 }, (_, idx) => (
        <Skeleton key={idx} className="h-12 w-full" />
      ))}
      <span className="sr-only">正在加载脱敏调用明细日志…</span>
    </div>
  );
}

export function LogsPage() {
  const { pollSec } = usePollInterval();
  const coarseNowMs = useCoarseNowMs();
  const { data: boot } = useQuery(bootstrapQueryOptions(pollSec));
  const isAdmin = boot?.session.role === "admin";

  const {
    urlState,
    apiFilter,
    clearEpoch,
    setQuery,
    setStatus,
    setModel,
    setScope,
    clearFilters,
  } = useLogsUrlFilters(isAdmin);

  const { headQuery, items, nextCursor, isLoadingMore, loadMore } = usePaginatedLogsQuery(
    apiFilter,
    pollSec,
  );

  // L1 浮层退场保活状态：{ detailOpen } 与 { logSnapshot } 严格解耦，关闭抽屉绝不清空快照
  const [detailOpen, setDetailOpen] = useState(false);
  const [logSnapshot, setLogSnapshot] = useState<UsageLogDto | null>(null);

  const hasData = headQuery.data !== undefined;
  const showInitialSkeleton = useDelayedFlag(!hasData && headQuery.isPending, 150);

  const activeFilter = hasActiveLogsFilter(urlState);
  const emptyKind = resolveLogsEmptyKind({
    itemCount: items.length,
    hasActiveFilter: activeFilter,
    todayRequests: urlState.scope === "mine" ? boot?.summary.todayRequests : undefined,
  });

  const modelOptions = buildModelFilterOptions({
    availableModels: boot?.availableModels ?? [],
    visibleLogs: items,
    selectedModel: urlState.model,
  });

  const maxDurationMs = computeMaxVisibleDurationMs(items);

  const handleOpenDetail = (log: UsageLogDto) => {
    setLogSnapshot(log);
    setDetailOpen(true);
  };

  return (
    <div className="flex flex-col gap-4">
      {/* 页头与零正文存储隐私声明（全视图唯一 bg-cta 主按钮在右上角） */}
      <header className="flex flex-wrap items-end justify-between gap-3">
        <div className="flex min-w-0 flex-col gap-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="eyebrow">KEYSET CURSOR · ZERO-PAYLOAD AUDIT</span>
            <Badge variant="ok" dot>
              网关零存储用户 Prompt 与补全正文
            </Badge>
          </div>
          <h2 className="text-xl font-semibold text-foreground">脱敏调用明细日志</h2>
          <p className="text-sm text-muted-foreground">
            仅留存请求耗时、首包 TTFT、Token 用量（含流中断估算标记）、命中渠道与纳美元实扣金额。
          </p>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            loading={headQuery.isFetching && !isLoadingMore}
            onClick={() => void headQuery.refetch()}
          >
            <RefreshCwIcon className="size-3.5" />
            <span>刷新</span>
          </Button>
          <Button asChild variant="cta" size="sm">
            <Link to="/playground">
              <TerminalIcon className="size-3.5" />
              <span>前往流式调试台</span>
            </Link>
          </Button>
        </div>
      </header>

      {/* URL 搜索与多维筛选栏（常驻挂载，支持全局 '/' 快捷聚焦与中文 IME 合成锁） */}
      <div className="surface flex flex-col gap-3 p-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <SearchInput
            key={clearEpoch}
            data-search-input=""
            aria-label="按模型、子密钥掩码或请求 ID 搜索"
            value={urlState.q}
            onSearchChange={setQuery}
            placeholder="按模型、子密钥掩码或 Request ID 检索（保留尾随空格，按 / 聚焦）…"
            className="min-w-60 flex-1"
          />

          <div className="flex flex-wrap items-center gap-2.5">
            {isAdmin && (
              <ToggleGroup
                type="single"
                size="sm"
                value={urlState.scope}
                onValueChange={(val) => {
                  if (val === "mine" || val === "all") {
                    setScope(val as LogScopeFilter);
                  }
                }}
                aria-label="日志审计视角"
              >
                <ToggleGroupItem value="mine">仅我的调用</ToggleGroupItem>
                <ToggleGroupItem value="all">全租户审计</ToggleGroupItem>
              </ToggleGroup>
            )}

            <ToggleGroup
              type="single"
              size="sm"
              value={urlState.status}
              onValueChange={(val) => {
                if (val === "all" || val === "ok" || val === "error") {
                  setStatus(val as LogStatusFilter);
                }
              }}
              aria-label="响应状态筛选"
            >
              <ToggleGroupItem value="all">全部状态</ToggleGroupItem>
              <ToggleGroupItem value="ok">成功 (2xx)</ToggleGroupItem>
              <ToggleGroupItem value="error">异常 (4xx/5xx)</ToggleGroupItem>
            </ToggleGroup>

            <Select
              value={urlState.model || ALL_MODELS_VALUE}
              onValueChange={(val) => setModel(val === ALL_MODELS_VALUE ? "" : val)}
            >
              <SelectTrigger
                aria-label="按模型筛选日志"
                className="h-8 w-52 px-2.5 text-xs md:text-xs"
              >
                <SelectValue placeholder="全部模型" />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={ALL_MODELS_VALUE} className="text-xs">
                  全部模型
                </SelectItem>
                {modelOptions.map((opt) => (
                  <SelectItem
                    key={opt.value}
                    value={opt.value}
                    className="font-mono text-xs"
                  >
                    {opt.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>

            {activeFilter && (
              <Button variant="ghost" size="xs" onClick={clearFilters}>
                <RotateCcwIcon className="size-3" />
                <span>清空筛选</span>
              </Button>
            )}
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2 border-t pt-2.5 text-xs text-muted-foreground">
          <div className="flex items-center gap-1.5">
            <ShieldCheckIcon className="size-3.5 shrink-0 text-ok" aria-hidden="true" />
            <span>隐私红线保护中：网关零存储用户 Prompt 与补全正文，点击或按 Enter 展开行快照。</span>
          </div>
          <div className="flex items-center gap-3 font-mono tabular-nums">
            <span>
              今日请求 <strong className="font-medium text-foreground">{formatInteger(boot?.summary.todayRequests)}</strong>
            </span>
            <span>·</span>
            <span>
              今日消耗{" "}
              <strong className="font-medium text-foreground">
                {formatNanoUsd(boot?.summary.todaySpendNanoUsd, { maximumFractionDigits: 4 })}
              </strong>
            </span>
          </div>
        </div>
      </div>

      {/* 后台静默刷新失败降级横幅（有缓存数据时绝不闪回骨架屏） */}
      {hasData && headQuery.isError && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-warn-soft px-4 py-3 text-xs"
        >
          <div className="flex min-w-0 items-center gap-2">
            <TriangleAlertIcon className="size-4 shrink-0 text-warn" aria-hidden="true" />
            <span className="font-medium text-warn">调用明细后台同步暂不可达</span>
            <span className="text-ink-2">当前保留已加载的本地日志快照供查阅。</span>
          </div>
          <Button
            variant="outline"
            size="xs"
            loading={headQuery.isFetching}
            onClick={() => void headQuery.refetch()}
          >
            <RefreshCwIcon className="size-3" />
            <span>重试同步</span>
          </Button>
        </div>
      )}

      {/* 主数据区：面板级 ErrorBoundary + 四态与双空态精确分流 */}
      <ErrorBoundary
        fallbackRender={({ error, resetErrorBoundary }) => (
          <Panel eyebrow="RENDER GUARD" title="调用明细视图局部渲染异常" errorHighlight>
            <p className="text-sm text-err">
              {error instanceof Error ? error.message : "未知渲染错误"}
            </p>
            <div className="mt-3">
              <Button variant="outline" size="sm" onClick={resetErrorBoundary}>
                重试渲染
              </Button>
            </div>
          </Panel>
        )}
      >
        {!hasData && headQuery.isPending ? (
          showInitialSkeleton ? (
            <LogsTableSkeleton />
          ) : null
        ) : !hasData && headQuery.isError ? (
          <Panel
            eyebrow="LOAD FAILED"
            title="加载调用明细日志失败"
            description={
              headQuery.error instanceof ApiClientError
                ? headQuery.error.message
                : "无法连接管控面拉取调用明细，请检查网络或服务运行状态。"
            }
            errorHighlight
          >
            <div className="flex justify-start pt-2">
              <Button
                variant="outline"
                size="sm"
                loading={headQuery.isFetching}
                onClick={() => void headQuery.refetch()}
              >
                <RefreshCwIcon className="size-3.5" />
                <span>重新加载</span>
              </Button>
            </div>
          </Panel>
        ) : emptyKind === "empty" ? (
          <section
            data-testid="logs-empty-state"
            className="surface flex flex-col items-center justify-center gap-3 px-6 py-16 text-center"
          >
            <div className="inline-flex size-11 items-center justify-center rounded-lg bg-sunken text-muted-foreground">
              <ScrollTextIcon className="size-5" aria-hidden="true" />
            </div>
            <div className="flex max-w-md flex-col gap-1">
              <h3 className="text-base font-semibold text-foreground">暂无任何调用明细记录</h3>
              <p className="text-sm text-muted-foreground">
                通过 OpenAI 兼容数据面 <code className="font-mono text-ink-2">/v1/chat/completions</code>{" "}
                或流式调试台发起请求后，脱敏路由指标与纳美元扣费明细将在此实时呈现。
              </p>
            </div>
            <div className="pt-1">
              <Button asChild variant="outline" size="sm">
                <Link to="/playground">
                  <TerminalIcon className="size-3.5" />
                  <span>前往流式调试台发起首条调用</span>
                </Link>
              </Button>
            </div>
          </section>
        ) : emptyKind === "filtered-empty" ? (
          <section
            data-testid="logs-filtered-empty-state"
            className="surface flex flex-col items-center justify-center gap-3 px-6 py-12 text-center"
          >
            <SearchXIcon className="size-6 text-muted-foreground" aria-hidden="true" />
            <div className="flex max-w-md flex-col gap-1">
              <h3 className="text-base font-semibold text-foreground">
                没有匹配当前筛选条件的调用记录
              </h3>
              <p className="text-xs text-muted-foreground">
                {urlState.q.trim()
                  ? `未找到包含「${urlState.q.trim()}」的模型、子密钥掩码或请求 ID，请放宽条件或一键清空筛选。`
                  : "当前状态或模型过滤条件下暂无匹配的调用日志。"}
              </p>
            </div>
            <Button
              variant="outline"
              size="sm"
              onClick={() => {
                clearFilters();
              }}
            >
              <RotateCcwIcon className="size-3.5" />
              <span>一键清空筛选</span>
            </Button>
          </section>
        ) : (
          <div className="surface overflow-hidden">
            {/* 内层独立滚动盒，表头 sticky + 内阴影防丢底线，绝不撑出整页横向滚动条 */}
            <div className="max-h-[calc(100dvh-16rem)] min-h-64 overflow-auto">
              <table className="w-full min-w-[66rem] border-collapse text-left text-sm">
                <thead className="sticky top-0 z-10 bg-sunken text-xs font-medium text-muted-foreground shadow-[inset_0_-1px_0_var(--border)]">
                  <tr>
                    <th scope="col" className="px-4 py-3 font-medium">
                      时间 / Request ID
                    </th>
                    <th scope="col" className="px-4 py-3 font-medium">
                      模型与流模式
                    </th>
                    <th scope="col" className="px-4 py-3 font-medium">
                      子密钥掩码 / 渠道
                    </th>
                    <th scope="col" className="px-4 py-3 font-medium">
                      输入 / 输出 Token
                    </th>
                    <th scope="col" className="px-4 py-3 text-right font-medium">
                      实扣金额
                    </th>
                    <th scope="col" className="px-4 py-3 font-medium">
                      TTFT / 总耗时
                    </th>
                    <th scope="col" className="px-4 py-3 font-medium">
                      状态与错误码
                    </th>
                  </tr>
                </thead>
                <tbody className="divide-y">
                  {items.map((log) => {
                    const statusMeta = resolveLogStatusPresentation(log.statusCode, log.errorCode);
                    const barPercent = computeDurationBarPercent(log.durationMs, maxDurationMs);
                    const isSelected = detailOpen && logSnapshot?.id === log.id;
                    const rowAriaLabel = `查看请求 ${log.requestId} 元数据详情：模型 ${log.model}，状态 ${log.statusCode}，耗时 ${formatLatencyMs(log.durationMs)}，实扣 ${formatNanoUsd(log.costNanoUsd, { maximumFractionDigits: 6 })}`;

                    return (
                      <tr
                        key={log.id}
                        data-log-id={log.id}
                        tabIndex={0}
                        aria-label={rowAriaLabel}
                        onClick={() => handleOpenDetail(log)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" || e.key === " ") {
                            e.preventDefault();
                            handleOpenDetail(log);
                          }
                        }}
                        className={cn(
                          "cursor-pointer transition-colors hover:bg-accent/50 focus-visible:bg-accent focus-visible:shadow-[inset_3px_0_0_var(--brand)] focus-visible:outline-none",
                          isSelected && "bg-accent shadow-[inset_3px_0_0_var(--brand)]",
                        )}
                      >
                        {/* 1. 时间与 Request ID */}
                        <td className="px-4 py-3 align-middle whitespace-nowrap">
                          <div className="flex flex-col gap-0.5">
                            <div className="flex items-center gap-1.5 text-xs">
                              <span className="font-mono font-medium tabular-nums text-foreground">
                                {formatTimestamp(log.createdAtMs)}
                              </span>
                              <span className="text-muted-foreground">
                                · {formatRelativeAge(log.createdAtMs, coarseNowMs)}
                              </span>
                            </div>
                            <code className="font-mono text-xs text-muted-foreground">
                              {log.requestId}
                            </code>
                          </div>
                        </td>

                        {/* 2. 模型与流式标志 */}
                        <td className="max-w-[15rem] px-4 py-3 align-middle">
                          <div className="flex flex-col gap-1">
                            <span className="truncate font-mono text-xs font-medium text-foreground">
                              {log.model}
                            </span>
                            <div className="flex flex-wrap items-center gap-1">
                              <Badge variant="neutral">
                                {log.isStream ? "SSE 流式" : "非流式"}
                              </Badge>
                              {log.failoverAttempts > 0 && (
                                <Badge variant="warn">重试 {log.failoverAttempts}</Badge>
                              )}
                            </div>
                          </div>
                        </td>

                        {/* 3. 子 Key 掩码与命中渠道 */}
                        <td className="max-w-[14rem] px-4 py-3 align-middle">
                          <div className="flex flex-col gap-0.5">
                            <code className="font-mono text-xs text-foreground">
                              {log.virtualKeyMask}
                            </code>
                            <span className="truncate text-xs text-muted-foreground">
                              {log.channelName ?? "—"}
                            </span>
                          </div>
                        </td>

                        {/* 4. 输入 / 输出 Token（含估算标识） */}
                        <td className="px-4 py-3 align-middle whitespace-nowrap">
                          <div className="flex items-center gap-1.5 font-mono text-xs tabular-nums">
                            <span className="text-foreground">
                              {formatInteger(log.promptTokens)}
                            </span>
                            <span className="text-muted-foreground">/</span>
                            <span className="text-foreground">
                              {formatInteger(log.completionTokens)}
                            </span>
                            {log.isEstimatedUsage && (
                              <Badge variant="warn" className="font-sans">
                                估算
                              </Badge>
                            )}
                          </div>
                        </td>

                        {/* 5. 实扣纳美元 */}
                        <td className="px-4 py-3 text-right align-middle whitespace-nowrap">
                          <div className="flex flex-col items-end gap-0.5 font-mono tabular-nums">
                            <span className="text-xs font-medium text-foreground">
                              {formatNanoUsd(log.costNanoUsd, {
                                minimumFractionDigits: 2,
                                maximumFractionDigits: 6,
                              })}
                            </span>
                            <span className="text-[11px] text-muted-foreground">
                              {formatInteger(log.costNanoUsd)} n$
                            </span>
                          </div>
                        </td>

                        {/* 6. TTFT 与总耗时 + 72px × 6px 行内相对迷你条（最小 2% 保底） */}
                        <td className="px-4 py-3 align-middle whitespace-nowrap">
                          <div className="flex flex-col gap-1">
                            <div className="flex items-center gap-2">
                              <span className="w-14 font-mono text-xs font-medium tabular-nums text-foreground">
                                {formatLatencyMs(log.durationMs)}
                              </span>
                              <div
                                aria-hidden="true"
                                className="h-[6px] w-[72px] shrink-0 overflow-hidden rounded-xs bg-accent"
                              >
                                <div
                                  data-testid="duration-mini-bar"
                                  className={cn(
                                    "h-full origin-left",
                                    statusMeta.isError ? "bg-err-dot" : "bg-ink-2",
                                  )}
                                  style={{ width: `${barPercent}%` }}
                                />
                              </div>
                            </div>
                            <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
                              TTFT {formatLatencyMs(log.ttftMs)}
                            </span>
                          </div>
                        </td>

                        {/* 7. 状态码与错误分类 */}
                        <td className="px-4 py-3 align-middle whitespace-nowrap">
                          <div className="flex flex-col gap-1">
                            <Badge variant={statusMeta.badgeVariant} dot pixel>
                              {statusMeta.statusLabel}
                            </Badge>
                            {log.errorCode && (
                              <code className="font-mono text-[11px] text-err">
                                {log.errorCode}
                              </code>
                            )}
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>

            {/* 底部键集游标追加分页栏 */}
            <div className="flex flex-wrap items-center justify-between gap-3 border-t bg-sunken px-4 py-2.5 text-xs text-muted-foreground">
              <span>
                当前已加载{" "}
                <strong className="font-mono font-medium tabular-nums text-foreground">
                  {formatInteger(items.length)}
                </strong>{" "}
                条脱敏元数据记录
                {urlState.model && modelOptions[0]?.isRetained
                  ? ` · 筛选项「${urlState.model}」滞留保护生效中`
                  : ""}
              </span>

              {nextCursor ? (
                <Button
                  variant="outline"
                  size="xs"
                  loading={isLoadingMore}
                  onClick={() => void loadMore()}
                >
                  <ChevronDownIcon className="size-3.5" />
                  <span>加载更多历史记录</span>
                </Button>
              ) : (
                <span className="font-mono text-[11px] text-muted-foreground">
                  已加载全部匹配记录
                </span>
              )}
            </div>
          </div>
        )}
      </ErrorBoundary>

      {/* 右侧只读元数据详情抽屉（退场保活快照） */}
      <LogDetailSheet
        open={detailOpen}
        logSnapshot={logSnapshot}
        onOpenChange={setDetailOpen}
      />
    </div>
  );
}
