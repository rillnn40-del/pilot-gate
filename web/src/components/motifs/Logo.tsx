import { SUN } from "./sun";

/**
 * 24x24 整数网格像素标志（V 形示例，可替换为产品首字母）：
 * 四周留 2px，每个色块严格为 4x4 整数坐标，自上而下对应 5 阶落日色。
 */
const BLOCKS: ReadonlyArray<readonly [number, number, number]> = [
  [2, 2, 0],
  [18, 2, 0],
  [2, 6, 1],
  [18, 6, 1],
  [6, 10, 2],
  [14, 10, 2],
  [6, 14, 3],
  [14, 14, 3],
  [10, 18, 4],
];

export function Logo({ size = 24, className }: { size?: number; className?: string }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width={size}
      height={size}
      shapeRendering="crispEdges"
      aria-hidden="true"
      className={className ? `shrink-0 ${className}` : "shrink-0"}
    >
      {BLOCKS.map(([x, y, colour]) => (
        <rect key={`${x}-${y}`} x={x} y={y} width={4} height={4} fill={SUN[colour]} />
      ))}
    </svg>
  );
}

export function LogoTile({ size = 32, className }: { size?: number; className?: string }) {
  const iconSize = Math.max(12, Math.round((size * 0.625) / 2) * 2);
  return (
    <span
      className={
        className
          ? `inline-flex shrink-0 items-center justify-center rounded-md bg-on-sun dark:bg-sunken dark:shadow-card ${className}`
          : "inline-flex shrink-0 items-center justify-center rounded-md bg-on-sun dark:bg-sunken dark:shadow-card"
      }
      style={{ width: size, height: size }}
    >
      <Logo size={iconSize} />
    </span>
  );
}
