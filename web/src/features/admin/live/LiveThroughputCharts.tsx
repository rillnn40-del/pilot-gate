import { useId, useState } from "react";

import { sunColorAt } from "@/components/motifs/sun";
import { Panel } from "@/components/ui/panel";
import { formatInteger } from "@/shared/format";
import type { LiveTrafficBucketDto } from "@/shared/types";

export interface LiveThroughputChartsProps {
  buckets: readonly LiveTrafficBucketDto[];
}

const CHART_HEIGHT = 120;
const BLOCK_HEIGHT = 4;
const BLOCK_GAP = 1;
const PITCH = BLOCK_HEIGHT + BLOCK_GAP; // 5px integer grid
const MAX_ROWS = Math.floor(CHART_HEIGHT / PITCH); // 24 integer rows
const BAR_WIDTH = 10;
const BAR_GAP = 4;

interface ZeroReflowPixelSeriesProps {
  buckets: readonly LiveTrafficBucketDto[];
  mode: "requests" | "tokens";
  label: string;
  emptyMessage: string;
  activeIndex: number | null;
  onActiveIndexChange: (index: number | null) => void;
}

/**
 * L4 1Hz 零强制重排纯 SVG 整数网格像素柱图：
 * - 全程零 getBoundingClientRect / clientWidth 读取，零 CSS/JS 几何过渡动画（Forced reflow = 0ms）；
 * - 严格整数像素坐标 + shapeRendering="crispEdges"；
 * - 主图（RPS）采用落日五色渐变并在含异常时整列让位给 --err-dot，副图（Tokens/s）采用墨色 --ink-2 建立清晰主次。
 */
function ZeroReflowPixelSeries({
  buckets,
  mode,
  label,
  emptyMessage,
  activeIndex,
  onActiveIndexChange,
}: ZeroReflowPixelSeriesProps) {
  const rawId = useId();
  const cleanId = rawId.replace(/[^a-zA-Z0-9_-]/g, "");
  const titleId = `live-pixel-series-${mode}-${cleanId}`;

  const values = buckets.map((b) => (mode === "requests" ? b.requests : b.tokens));
  const hasPositive = values.some((v) => v > 0);

  if (buckets.length === 0 || !hasPositive) {
    return (
      <div
        role="img"
        aria-label={`${label}：暂无数据`}
        className="flex min-h-[144px] w-full flex-col items-center justify-center gap-1 rounded-lg bg-sunken px-4 py-6 text-center"
      >
        <span className="eyebrow">NO DATA</span>
        <span className="text-xs text-muted-foreground">{emptyMessage}</span>
      </div>
    );
  }

  const maxVal = Math.max(1, ...values);
  const count = buckets.length;
  const svgWidth = Math.max(BAR_WIDTH, count * (BAR_WIDTH + BAR_GAP) - BAR_GAP);
  const firstLabel = buckets[0]?.label ?? "";
  const lastLabel = buckets[count - 1]?.label ?? "";

  return (
    <div
      className="flex flex-col gap-2.5"
      onMouseLeave={() => onActiveIndexChange(null)}
    >
      <div className="flex w-full items-center justify-center rounded-lg bg-sunken px-3 py-3">
        <svg
          width={svgWidth}
          height={CHART_HEIGHT}
          viewBox={`0 0 ${svgWidth} ${CHART_HEIGHT}`}
          shapeRendering="crispEdges"
          role="img"
          aria-labelledby={titleId}
          data-testid={`live-pixel-chart-${mode}`}
          className="max-w-full overflow-visible"
        >
          <title id={titleId}>{label}</title>
          {buckets.map((bucket, idx) => {
            const val = mode === "requests" ? bucket.requests : bucket.tokens;
            const rows = val > 0 ? Math.max(1, Math.round((val / maxVal) * MAX_ROWS)) : 0;
            const x = idx * (BAR_WIDTH + BAR_GAP);
            const isHovered = activeIndex === idx;
            const hasErrors = bucket.errors > 0;

            return (
              <g
                key={bucket.secondEpoch}
                onMouseEnter={() => onActiveIndexChange(idx)}
              >
                {isHovered && (
                  <rect
                    x={Math.max(0, x - 1)}
                    y={0}
                    width={BAR_WIDTH + 2}
                    height={CHART_HEIGHT}
                    fill="var(--accent)"
                  />
                )}
                <rect x={x} y={0} width={BAR_WIDTH} height={CHART_HEIGHT} fill="transparent" />
                {Array.from({ length: rows }, (_, r) => {
                  const y = CHART_HEIGHT - (r + 1) * PITCH + BLOCK_GAP;
                  const t = 1 - (r + 1) / MAX_ROWS;
                  const fill =
                    mode === "requests"
                      ? hasErrors
                        ? "var(--err-dot)"
                        : sunColorAt(t)
                      : "var(--ink-2)";
                  return (
                    <rect
                      key={r}
                      x={x}
                      y={y}
                      width={BAR_WIDTH}
                      height={BLOCK_HEIGHT}
                      fill={fill}
                    />
                  );
                })}
              </g>
            );
          })}
        </svg>
      </div>

      <div className="flex items-center justify-between font-mono text-xs tabular-nums text-muted-foreground">
        <span>{firstLabel}</span>
        <span>最近 {count} 秒窗口 (1Hz)</span>
        <span>{lastLabel}</span>
      </div>
    </div>
  );
}

export function LiveThroughputCharts({ buckets }: LiveThroughputChartsProps) {
  const [activeIndex, setActiveIndex] = useState<number | null>(null);

  const inspectedBucket =
    (activeIndex !== null ? buckets[activeIndex] : undefined) ??
    buckets[buckets.length - 1] ??
    null;

  return (
    <div className="grid gap-4 lg:grid-cols-2">
      {/* 主图：最近 30 秒每秒请求与异常脉冲（落日五色渐变 + 异常让位 --err-dot） */}
      <Panel
        eyebrow="1HZ REQUESTS & ERRORS"
        title="最近 30 秒请求与异常吞吐"
        description="纯 SVG 整数像素柱（零重排动画），单秒出现上游或限流错误时整列让位绯红警示色。"
        action={
          <div className="flex items-center gap-3 text-xs text-muted-foreground">
            <span className="inline-flex items-center gap-1.5">
              <span aria-hidden="true" className="size-2 bg-sun" />
              <span>正常</span>
            </span>
            <span className="inline-flex items-center gap-1.5">
              <span aria-hidden="true" className="size-2 bg-err-dot" />
              <span>含异常</span>
            </span>
          </div>
        }
        bodyClassName="gap-3"
      >
        <div className="flex flex-wrap items-baseline justify-between gap-2 font-mono text-xs tabular-nums">
          <span className="text-muted-foreground">
            采样秒 <strong className="text-foreground">{inspectedBucket?.label ?? "—"}</strong>
          </span>
          <div className="flex items-center gap-3">
            <span>
              请求{" "}
              <strong className="text-sm font-semibold text-foreground">
                {inspectedBucket ? formatInteger(inspectedBucket.requests) : "—"}
              </strong>{" "}
              req/s
            </span>
            <span>·</span>
            <span className={inspectedBucket && inspectedBucket.errors > 0 ? "text-err" : "text-muted-foreground"}>
              异常{" "}
              <strong className="font-semibold">
                {inspectedBucket ? formatInteger(inspectedBucket.errors) : "—"}
              </strong>
            </span>
          </div>
        </div>

        <ZeroReflowPixelSeries
          buckets={buckets}
          mode="requests"
          label="最近 30 秒每秒请求量与异常像素柱状图"
          emptyMessage="最近 30 秒暂无网关代理请求"
          activeIndex={activeIndex}
          onActiveIndexChange={setActiveIndex}
        />
      </Panel>

      {/* 副图：最近 30 秒每秒 Token 结算吞吐（墨色单色像素柱，与主图形成克制主次对比） */}
      <Panel
        eyebrow="1HZ TOKEN THROUGHPUT"
        title="最近 30 秒 Token 吞吐速率"
        description="按每秒完成的输入与输出总 Token 聚合，反映实时流式推理负载水位。"
        action={
          <span className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
            <span aria-hidden="true" className="size-2 bg-ink-2" />
            <span>Tokens / s</span>
          </span>
        }
        bodyClassName="gap-3"
      >
        <div className="flex flex-wrap items-baseline justify-between gap-2 font-mono text-xs tabular-nums">
          <span className="text-muted-foreground">
            采样秒 <strong className="text-foreground">{inspectedBucket?.label ?? "—"}</strong>
          </span>
          <span>
            吞吐{" "}
            <strong className="text-sm font-semibold text-foreground">
              {inspectedBucket ? formatInteger(inspectedBucket.tokens) : "—"}
            </strong>{" "}
            tok/s
          </span>
        </div>

        <ZeroReflowPixelSeries
          buckets={buckets}
          mode="tokens"
          label="最近 30 秒每秒 Token 吞吐像素柱状图"
          emptyMessage="最近 30 秒暂无 Token 结算记录"
          activeIndex={activeIndex}
          onActiveIndexChange={setActiveIndex}
        />
      </Panel>
    </div>
  );
}
