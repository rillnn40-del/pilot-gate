import { useId } from "react";

import { cn } from "@/lib/utils";

import { SUN } from "./sun";

export type SegmentTone = "sun-1" | "sun-2" | "sun-3" | "sun-4" | "sun-5" | "ok" | "warn" | "err" | "muted";

export interface SegmentItem {
  id: string;
  label: string;
  value: number | null | undefined;
  formattedValue?: string;
  tone?: SegmentTone;
}

export interface SegmentBarProps {
  segments: readonly SegmentItem[];
  /** 读屏无障碍标签名称，必填。 */
  label: string;
  emptyMessage?: string;
  className?: string;
}

const TONE_BG: Record<SegmentTone, string> = {
  "sun-1": "bg-sun-1",
  "sun-2": "bg-sun-2",
  "sun-3": "bg-sun-3",
  "sun-4": "bg-sun-4",
  "sun-5": "bg-sun-5",
  ok: "bg-ok-dot",
  warn: "bg-warn-dot",
  err: "bg-err-dot",
  muted: "bg-faint",
};

const FALLBACK_SUN_TONES: readonly SegmentTone[] = ["sun-1", "sun-2", "sun-3", "sun-4", "sun-5"];

function safePositive(v: number | null | undefined): number {
  return typeof v === "number" && Number.isFinite(v) && v > 0 ? v : 0;
}

/**
 * 比例构成条（L2 console-ui-craft + L3 sunset-paper-ui）：
 * - 轨道高 8px (h-2)，非零分段间留 2px 缝 (gap-0.5)；
 * - 值为 0 的维度不画进条内，但保留在图例中并降至 60% 不透明度；
 * - 严格防护除零与非有限数，未知值显 "—"，绝不产出 NaN%；
 * - 使用清洗冒号后的 useId 关联无障碍说明。
 */
export function SegmentBar({
  segments,
  label,
  emptyMessage = "暂无构成数据",
  className,
}: SegmentBarProps) {
  const rawId = useId();
  const cleanId = rawId.replace(/[^a-zA-Z0-9_-]/g, "");
  const summaryId = `segment-bar-${cleanId}`;

  if (segments.length === 0) {
    return (
      <div
        role="img"
        aria-label={`${label}：暂无数据`}
        className={cn(
          "flex flex-col items-center justify-center gap-1 rounded-lg bg-sunken px-4 py-5 text-center",
          className,
        )}
      >
        <span className="eyebrow">NO DATA</span>
        <span className="text-xs text-muted-foreground">{emptyMessage}</span>
      </div>
    );
  }

  const normalized = segments.map((seg, idx) => {
    const known = typeof seg.value === "number" && Number.isFinite(seg.value);
    const val = safePositive(seg.value);
    const tone: SegmentTone = seg.tone ?? FALLBACK_SUN_TONES[idx % SUN.length] ?? "sun-3";
    return { ...seg, known, val, tone };
  });

  const total = normalized.reduce((acc, item) => acc + item.val, 0);
  const nonZero = normalized.filter((item) => item.val > 0);

  const summaryText =
    total > 0
      ? `${label}：${normalized
          .map((item) => {
            const pct = Math.round((item.val / total) * 100);
            return `${item.label} ${pct}%`;
          })
          .join("，")}`
      : `${label}：暂无有效占比数据`;

  return (
    <div role="img" aria-label={summaryText} aria-describedby={summaryId} className={cn("flex flex-col gap-2.5", className)}>
      <span id={summaryId} className="sr-only">
        {summaryText}
      </span>
      <div className="flex h-2 w-full overflow-hidden rounded-xs bg-accent gap-0.5">
        {nonZero.map((item) => (
          <span
            key={item.id}
            className={cn("h-full min-w-1 transition-transform duration-500", TONE_BG[item.tone])}
            style={{ flexGrow: item.val, flexBasis: 0 }}
          />
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-xs">
        {normalized.map((item) => {
          const pctText = !item.known
            ? "—"
            : total > 0
              ? `${((item.val / total) * 100).toFixed(1)}%`
              : "0.0%";
          return (
            <div key={item.id} className="inline-flex items-center gap-1.5">
              <span
                aria-hidden="true"
                className={cn("size-2 shrink-0", TONE_BG[item.tone], item.val === 0 && "opacity-60")}
              />
              <span className={cn(item.val === 0 ? "text-muted-foreground" : "text-ink-2")}>
                {item.label}
              </span>
              <span className="font-mono tabular-nums text-muted-foreground">
                {item.formattedValue ?? (item.known ? String(item.val) : "—")} ({pctText})
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}
