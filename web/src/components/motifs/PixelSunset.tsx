import { useMemo } from "react";

import { SUN } from "./sun";

export interface SunCell {
  x: number;
  y: number;
  band: number;
}

// 从圆心往下，按半径比例依次是：亮、缝、亮、缝、亮、缝。剩余行保持点亮。
const LOWER_HALF = [0.25, 0.083, 0.167, 0.083, 0.167, 0.167] as const;

function slitRows(radius: number): Set<number> {
  const rows = new Set<number>();
  let y = radius;
  LOWER_HALF.forEach((fraction, index) => {
    const height = Math.max(1, Math.round(fraction * radius));
    if (index % 2 === 1) {
      for (let offset = 0; offset < height; offset++) rows.add(y + offset);
    }
    y += height;
  });
  return rows;
}

export function buildSunCells(radius: number): SunCell[] {
  const size = radius * 2;
  const centre = radius - 0.5;
  const limit = (radius - 0.2) ** 2;
  const slits = slitRows(radius);
  const cells: SunCell[] = [];
  for (let y = 0; y < size; y++) {
    if (slits.has(y)) continue;
    for (let x = 0; x < size; x++) {
      if ((x - centre) ** 2 + (y - centre) ** 2 > limit) continue;
      let band = Math.min(SUN.length - 1, Math.floor((y / size) * SUN.length));
      const bandEnd = Math.floor(((band + 1) * size) / SUN.length) - 1;
      if (band < SUN.length - 1 && y === bandEnd && (x + y) % 2 === 0) band += 1;
      cells.push({ x, y, band });
    }
  }
  return cells;
}

export interface PixelSunsetProps {
  /** 圆盘半径，单位为格（建议 >= 6）。 */
  radius?: number;
  /** 每格边长，px（整数）。 */
  cell?: number;
  /** 格间距，px（整数）。 */
  gap?: number;
  /**
   * CSS 门控静态内核开关（默认 true）：
   * - 未加载 tactile-console-motion 的 `@keyframes pixel-in` / `.animate-pixel-in` 时天然为纯静态；
   * - 加载扩展 P2 样式后自动获得从下往上的确定性错峰浮现，无需胶水代码；
   * - 明确需要始终静态时传 `animated={false}`。
   */
  animated?: boolean;
  className?: string;
}

export function PixelSunset({ radius = 14, cell = 10, gap = 2, animated = true, className }: PixelSunsetProps) {
  const cells = useMemo(() => buildSunCells(radius), [radius]);
  const rows = radius * 2;
  const pitch = cell + gap;
  const extent = rows * pitch - gap;

  return (
    <svg
      width={extent}
      height={extent}
      viewBox={`0 0 ${extent} ${extent}`}
      shapeRendering="crispEdges"
      aria-hidden="true"
      className={className ? `shrink-0 ${className}` : "shrink-0"}
    >
      {cells.map(({ x, y, band }) => (
        <rect
          key={`${x}-${y}`}
          x={x * pitch}
          y={y * pitch}
          width={cell}
          height={cell}
          fill={SUN[band]}
          className={animated ? "animate-pixel-in" : undefined}
          style={
            animated
              ? {
                  transformBox: "fill-box",
                  transformOrigin: "center",
                  animationDelay: `${(rows - 1 - y) * 22 + ((x * 7 + y * 13) % 5) * 18}ms`,
                }
              : undefined
          }
        />
      ))}
    </svg>
  );
}
