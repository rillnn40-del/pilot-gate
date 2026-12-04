/** 五色落日阶梯（由黄到红）。替换品牌色阶时同步更新 theme.css 的 --color-sun-1..5 与两条渐变。 */
export const SUN = ["#ffd800", "#ffaf00", "#ff8205", "#fa500f", "#e10500"] as const;

const STOPS = [
  [255, 216, 0],
  [255, 175, 0],
  [255, 130, 5],
  [250, 80, 15],
  [225, 5, 0],
] as const;

/** 按 [0, 1] 归一化位置在五色落日间线性插值，返回 `rgb(r g b)` 字符串。 */
export function sunColorAt(t: number): string {
  const clamped = Math.min(1, Math.max(0, Number.isFinite(t) ? t : 0));
  const scaled = clamped * (STOPS.length - 1);
  const index = Math.min(STOPS.length - 2, Math.floor(scaled));
  const f = scaled - index;
  const a = STOPS[index] ?? STOPS[0];
  const b = STOPS[index + 1] ?? STOPS[4];
  const r = Math.round(a[0] + (b[0] - a[0]) * f);
  const g = Math.round(a[1] + (b[1] - a[1]) * f);
  const bl = Math.round(a[2] + (b[2] - a[2]) * f);
  return `rgb(${r} ${g} ${bl})`;
}
