// PixelMeter.tsx — 分格进度条唯一内核（tactile-console-motion 扩展 P1）
// 本文件在 tactile-console-motion/assets 与 sunset-paper-ui/assets 中保持逐字节一致，改动时两边同步。
// 未加载 tactile 的 pixel-in 动效 CSS 时，animate-pixel-in 类与 animationDelay 不产生任何效果，组件即为静态内核。
// 未点亮格子读取 --cell-off；没有定义时回退到 8% 文字色，视觉 Skill 可在自己的令牌里覆盖 --cell-off。
/** 要点亮的格数。只要数值大于 0 就至少亮一格。 */
export function litCells(percent: number | null | undefined, cells: number): number {
  if (typeof percent !== "number" || !Number.isFinite(percent) || percent <= 0) return 0;
  return Math.min(cells, Math.max(1, Math.round((Math.min(100, percent) / 100) * cells)));
}

interface PixelMeterProps {
  /** 0 到 100。未知时传 null。 */
  percent: number | null | undefined;
  /** 读屏名称，必填。 */
  label: string;
  cells?: number;
  /** 第 index 格的颜色。默认跟随文字色。 */
  colorAt?: (index: number, cells: number) => string;
  className?: string;
}

export function PixelMeter({ percent, label, cells = 24, colorAt, className }: PixelMeterProps) {
  const known = typeof percent === "number" && Number.isFinite(percent);
  const pct = known ? Math.min(100, Math.max(0, percent)) : 0;
  const lit = litCells(percent, cells);

  return (
    <div
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(pct)}
      aria-valuetext={known ? `${Math.round(pct)}%` : "暂无数据"}
      className={className ? `grid w-full gap-0.5 ${className}` : "grid w-full gap-0.5"}
      style={{ gridTemplateColumns: `repeat(${cells}, minmax(0, 1fr))` }}
    >
      {Array.from({ length: cells }, (_, index) =>
        index < lit ? (
          <span
            key={index}
            className="aspect-square animate-pixel-in"
            style={{ background: colorAt?.(index, cells) ?? "currentColor", animationDelay: `${index * 14}ms` }}
          />
        ) : (
          <span key={index} className="aspect-square" style={{ background: "var(--cell-off, color-mix(in oklab, currentColor 8%, transparent))" }} />
        ),
      )}
    </div>
  );
}
