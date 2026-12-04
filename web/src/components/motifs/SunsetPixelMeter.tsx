import { PixelMeter } from "./PixelMeter"; // 内核：assets/PixelMeter.tsx（与 tactile-console-motion/assets/PixelMeter.tsx 逐字节一致）
import { sunColorAt } from "./sun";

export interface SunsetPixelMeterProps {
  /** 0 到 100；未知时传 null 或 undefined。 */
  percent: number | null | undefined;
  /** 读屏名称，必填。 */
  label: string;
  /** "sun" 给主指标，"ink" 给次要指标。 */
  tone?: "sun" | "ink";
  cells?: number;
  /** 数值不超过该阈值时整条切换为警告色，传 null 关闭。 */
  warnAt?: number | null;
  /** 数值不超过该阈值时整条切换为错误色，传 null 关闭。 */
  lowAt?: number | null;
  className?: string;
}

/**
 * 落日暖纸视觉包装层：只负责把 tone 与阈值映射为 colorAt，
 * 格数计算、无障碍属性与逐格点亮均委托给 PixelMeter 内核；逐格点亮动效需加载 tactile-console-motion 的扩展样式。
 */
export function SunsetPixelMeter({
  percent,
  label,
  tone = "sun",
  cells = 24,
  warnAt = 30,
  lowAt = 10,
  className,
}: SunsetPixelMeterProps) {
  const known = typeof percent === "number" && Number.isFinite(percent);
  const pct = known ? Math.min(100, Math.max(0, percent)) : 0;
  const level = !known ? "ok" : lowAt != null && pct <= lowAt ? "low" : warnAt != null && pct <= warnAt ? "warn" : "ok";

  const colorAt = (index: number, total: number): string => {
    if (level === "low") return "var(--err-dot)";
    if (level === "warn") return "var(--warn-dot)";
    if (tone === "ink") return "var(--foreground)";
    return sunColorAt(total > 1 ? index / (total - 1) : 0);
  };

  return <PixelMeter percent={percent} label={label} cells={cells} colorAt={colorAt} className={className} />;
}
