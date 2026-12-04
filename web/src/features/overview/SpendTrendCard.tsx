import { RotateCcwIcon, TriangleAlertIcon } from "lucide-react";
import { useState } from "react";
import { ErrorBoundary, type FallbackProps } from "react-error-boundary";

import { PixelBars } from "@/components/motifs/PixelBars";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Panel } from "@/components/ui/panel";
import { Skeleton, useDelayedFlag } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { formatInteger, formatNanoUsd } from "@/shared/format";
import type { WalletBucketDto } from "@/shared/types";

import { buildWalletTrendSummary, type SpendTrendMetric } from "./walletModel";

export interface SpendTrendCardProps {
  buckets: readonly WalletBucketDto[] | undefined;
  isInitialPending: boolean;
}

function TrendErrorFallback({ resetErrorBoundary }: FallbackProps) {
  return (
    <div
      role="alert"
      className="flex min-h-36 flex-col items-center justify-center gap-2 rounded-lg bg-sunken px-4 py-6 text-center"
    >
      <TriangleAlertIcon className="size-4 text-warn" aria-hidden="true" />
      <p className="text-xs text-ink-2">趋势图渲染遇到局部异常，账本与余额不受影响。</p>
      <Button variant="outline" size="xs" onClick={resetErrorBoundary}>
        <RotateCcwIcon />
        <span>重新渲染图表</span>
      </Button>
    </div>
  );
}

export function SpendTrendCard({ buckets, isInitialPending }: SpendTrendCardProps) {
  const [metric, setMetric] = useState<SpendTrendMetric>("spend");
  const [pickedIndex, setPickedIndex] = useState<number | null>(null);
  const showSkeleton = useDelayedFlag(isInitialPending && buckets === undefined, 150);

  const summary = buildWalletTrendSummary(buckets, metric);
  const lastIndex = summary.points.length > 0 ? summary.points.length - 1 : null;
  const effectiveIndex =
    pickedIndex !== null && summary.points[pickedIndex] !== undefined ? pickedIndex : lastIndex;
  const activePoint = effectiveIndex !== null ? summary.points[effectiveIndex] : undefined;

  return (
    <Panel
      eyebrow="14-DAY ACTIVITY"
      title="最近 14 日消费与请求趋势"
      description="按自然日汇总每日消费金额与代理请求量；点击任一像素柱可检视当日明细。"
      action={
        <div className="flex flex-wrap items-center gap-2">
          {summary.totalFailedRequests > 0 && (
            <Badge variant="err" dot>
              异常请求 {formatInteger(summary.totalFailedRequests)}
            </Badge>
          )}
          <ToggleGroup
            type="single"
            size="sm"
            value={metric}
            onValueChange={(val) => {
              if (val === "spend" || val === "requests") {
                setMetric(val);
              }
            }}
            aria-label="切换最近 14 日趋势指标"
          >
            <ToggleGroupItem value="spend">消费额</ToggleGroupItem>
            <ToggleGroupItem value="requests">请求数</ToggleGroupItem>
          </ToggleGroup>
        </div>
      }
      bodyClassName="gap-4"
    >
      <ErrorBoundary FallbackComponent={TrendErrorFallback} resetKeys={[metric, buckets?.length]}>
        {buckets === undefined && isInitialPending ? (
          showSkeleton ? (
            <Skeleton className="h-40 w-full rounded-lg" />
          ) : (
            <div className="min-h-40" aria-hidden="true" />
          )
        ) : !summary.hasAnyActivity ? (
          <PixelBars
            points={[]}
            label="最近 14 日消费与请求趋势"
            emptyMessage="最近 14 日尚无模型调用与扣费记录，发起请求后将自动生成每日像素柱状分布。"
            className="min-h-40"
          />
        ) : (
          <div className="grid items-center gap-4 lg:grid-cols-[minmax(0,1fr)_15rem]">
            <div className="flex min-w-0 flex-col justify-between gap-3 rounded-lg bg-sunken p-4">
              <div className="flex items-center justify-center overflow-x-auto py-1">
                <PixelBars
                  points={summary.points}
                  label={
                    metric === "spend"
                      ? "最近 14 日每日消费金额像素柱状图"
                      : "最近 14 日每日代理请求数像素柱状图"
                  }
                  height={120}
                  block={4}
                  gap={1}
                  barWidth={12}
                  barGap={8}
                  showEdgeLabels
                  onPick={(_, idx) => setPickedIndex(idx)}
                />
              </div>

              {/* 8px 直角色块图例 */}
              <div className="flex flex-wrap items-center justify-between gap-2 border-t pt-2.5 text-xs text-muted-foreground">
                <div className="flex flex-wrap items-center gap-4">
                  <span className="inline-flex items-center gap-1.5">
                    <span aria-hidden="true" className="size-2 shrink-0 bg-sun" />
                    <span>正常调用桶</span>
                  </span>
                  <span className="inline-flex items-center gap-1.5">
                    <span aria-hidden="true" className="size-2 shrink-0 bg-err-dot" />
                    <span>含失败请求</span>
                  </span>
                </div>
                <span className="font-mono tabular-nums text-ink-2">
                  14d 合计 {formatNanoUsd(summary.totalSpendNanoUsd)} · {formatInteger(summary.totalRequests)} 次
                </span>
              </div>
            </div>

            {/* 选中日 / 最新日精确读数面板 */}
            <dl className="flex flex-col gap-3 rounded-lg bg-sunken p-4 text-xs">
              <div className="flex items-center justify-between gap-2 border-b pb-2">
                <dt className="text-muted-foreground">检视日期</dt>
                <dd className="flex items-center gap-1.5 font-mono font-medium tabular-nums text-foreground">
                  <span>{activePoint?.label ?? "—"}</span>
                  {effectiveIndex === lastIndex && <Badge variant="outline">最新</Badge>}
                </dd>
              </div>
              <div className="flex items-center justify-between gap-2">
                <dt className="text-muted-foreground">当日消费</dt>
                <dd className="font-mono text-sm font-semibold tabular-nums text-foreground">
                  {formatNanoUsd(activePoint?.spendNanoUsd, { maximumFractionDigits: 4 })}
                </dd>
              </div>
              <div className="flex items-center justify-between gap-2">
                <dt className="text-muted-foreground">代理请求数</dt>
                <dd className="font-mono text-sm font-semibold tabular-nums text-foreground">
                  {formatInteger(activePoint?.requests)}
                </dd>
              </div>
              <div className="flex items-center justify-between gap-2">
                <dt className="text-muted-foreground">失败请求数</dt>
                <dd
                  className={
                    (activePoint?.failedRequests ?? 0) > 0
                      ? "font-mono text-sm font-semibold tabular-nums text-err"
                      : "font-mono text-sm font-medium tabular-nums text-ink-2"
                  }
                >
                  {formatInteger(activePoint?.failedRequests)}
                </dd>
              </div>
            </dl>
          </div>
        )}
      </ErrorBoundary>
    </Panel>
  );
}
