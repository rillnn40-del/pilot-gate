import { useId } from "react";

import { cn } from "@/lib/utils";

import { sunColorAt } from "./sun";

export type PixelBarTone = "ok" | "err" | "muted";

export interface PixelBarPoint {
  label?: string;
  value: number;
  tone?: PixelBarTone;
}

export interface PixelBarsProps {
  /** 纯数值序列或带状态语义的数据点序列。 */
  values?: readonly number[];
  points?: readonly PixelBarPoint[];
  /** 读屏描述名称，必填。 */
  label: string;
  /** 绘图区像素高度（整数），默认 120。 */
  height?: number;
  /** 单个像素块高度（整数），默认 4。 */
  block?: number;
  /** 纵向像素块间距（整数），默认 1。 */
  gap?: number;
  /** 单列像素块宽度（整数），默认 8。 */
  barWidth?: number;
  /** 列间距（整数），默认 3。 */
  barGap?: number;
  /** 当无数据或全部为 0 时是否切换为凹面空状态块，默认 true。 */
  emptyWhenAllZero?: boolean;
  /** 空状态说明文案。 */
  emptyMessage?: string;
  /** 是否在底部展示首尾坐标刻度标签（仅传 points 且含 label 时生效）。 */
  showEdgeLabels?: boolean;
  onPick?: (point: PixelBarPoint, index: number) => void;
  className?: string;
}

function toneFill(tone: PixelBarTone | undefined, t: number): string {
  if (tone === "err") return "var(--err-dot)";
  if (tone === "muted") return "var(--faint)";
  return sunColorAt(t);
}

/**
 * 纯 SVG 整数网格像素柱状图：
 * - 严格整数坐标 + shapeRendering="crispEdges"，零第三方图表库运行时样式注入；
 * - 正常柱从底（红）到顶（黄）按绘图区绝对高度取色，异常柱整根让位给 --err-dot；
 * - 遵守 L2 无数据空态与 useId 冒号清洗规则，绝不产生 NaN 坐标或空坐标轴。
 */
export function PixelBars({
  values,
  points,
  label,
  height = 120,
  block = 4,
  gap = 1,
  barWidth = 8,
  barGap = 3,
  emptyWhenAllZero = true,
  emptyMessage = "当前时间窗口暂无请求记录",
  showEdgeLabels = false,
  onPick,
  className,
}: PixelBarsProps) {
  const rawId = useId();
  const cleanId = rawId.replace(/[^a-zA-Z0-9_-]/g, "");
  const titleId = `pixel-bars-title-${cleanId}`;

  const normalized: PixelBarPoint[] = points
    ? points.map((p) => ({
        label: p.label,
        value: Number.isFinite(p.value) && p.value > 0 ? p.value : 0,
        tone: p.tone ?? "ok",
      }))
    : (values ?? []).map((v) => ({
        value: Number.isFinite(v) && v > 0 ? v : 0,
        tone: "ok",
      }));

  const hasPositive = normalized.some((item) => item.value > 0);
  if (normalized.length === 0 || (emptyWhenAllZero && !hasPositive)) {
    return (
      <div
        role="img"
        aria-label={`${label}：暂无数据`}
        className={cn(
          "flex min-h-28 w-full flex-col items-center justify-center gap-1 rounded-lg bg-sunken px-4 py-6 text-center",
          className,
        )}
      >
        <span className="eyebrow">NO DATA</span>
        <span className="text-xs text-muted-foreground">{emptyMessage}</span>
      </div>
    );
  }

  const safeHeight = Math.max(8, Math.round(height));
  const safeBlock = Math.max(2, Math.round(block));
  const safeGap = Math.max(1, Math.round(gap));
  const safeBarWidth = Math.max(2, Math.min(12, Math.round(barWidth)));
  const safeBarGap = Math.max(1, Math.round(barGap));

  const pitch = safeBlock + safeGap;
  const maxRows = Math.max(1, Math.floor(safeHeight / pitch));
  const maxVal = Math.max(1, ...normalized.map((item) => item.value));
  const svgWidth = Math.max(safeBarWidth, normalized.length * (safeBarWidth + safeBarGap) - safeBarGap);

  const firstLabel = normalized[0]?.label;
  const lastLabel = normalized[normalized.length - 1]?.label;

  return (
    <div className={cn("flex flex-col gap-2", className)}>
      <svg
        width={svgWidth}
        height={safeHeight}
        viewBox={`0 0 ${svgWidth} ${safeHeight}`}
        shapeRendering="crispEdges"
        role="img"
        aria-labelledby={titleId}
        className="max-w-full overflow-visible"
      >
        <title id={titleId}>{label}</title>
        {normalized.map((point, index) => {
          const x = index * (safeBarWidth + safeBarGap);
          const rows = point.value > 0 ? Math.max(1, Math.round((point.value / maxVal) * maxRows)) : 0;
          return (
            <g
              key={index}
              className={onPick ? "cursor-pointer" : undefined}
              onClick={onPick ? () => onPick(point, index) : undefined}
            >
              {/* 整列透明热区，保证矮柱子也可轻松点中 */}
              <rect x={x} y={0} width={safeBarWidth} height={safeHeight} fill="transparent" />
              {Array.from({ length: rows }, (_, r) => {
                const y = safeHeight - (r + 1) * pitch + safeGap;
                const t = 1 - (r + 1) / maxRows;
                return (
                  <rect
                    key={`${index}-${r}`}
                    x={x}
                    y={y}
                    width={safeBarWidth}
                    height={safeBlock}
                    fill={toneFill(point.tone, t)}
                  />
                );
              })}
            </g>
          );
        })}
      </svg>
      {showEdgeLabels && (firstLabel || lastLabel) && (
        <div className="flex items-center justify-between font-mono text-xs tabular-nums text-muted-foreground">
          <span>{firstLabel ?? ""}</span>
          <span>{lastLabel ?? ""}</span>
        </div>
      )}
    </div>
  );
}
