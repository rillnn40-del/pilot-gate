import { formatNanoUsd, parseUsdToNano } from "../../../shared/format";
import type { ModelPricingDto } from "../../../shared/types";

export type PricingStatusFilter = "all" | "enabled" | "disabled";

export interface PricingFilterCriteria {
  query: string;
  status: PricingStatusFilter;
}

export interface PricingCatalogSummary {
  total: number;
  enabled: number;
  disabled: number;
}

const NANO_SCALE_BIG = 1_000_000_000n;

function isFiniteNonNegative(val: unknown): val is number {
  return typeof val === "number" && Number.isFinite(val) && val >= 0;
}

/**
 * 纯 BigInt 将纳美元整数无损转换为标准十进制美元字符串（去除多余尾随 0，绝不使用浮点除法）。
 */
export function nanoToUsdInputString(nanoUsd: number): string {
  if (!isFiniteNonNegative(nanoUsd)) return "0";
  const raw = BigInt(Math.trunc(nanoUsd));
  if (raw <= 0n) return "0";

  const whole = raw / NANO_SCALE_BIG;
  const rem = raw % NANO_SCALE_BIG;
  if (rem === 0n) {
    return whole.toString();
  }
  const frac = rem.toString().padStart(9, "0").replace(/0+$/, "");
  return `${whole.toString()}.${frac}`;
}

/**
 * 将纳美元转换为供 NumericDraftInput 绑定的受控数值（保留十进制最短精确语义）。
 */
export function nanoToUsdInputNumber(nanoUsd: number): number {
  return Number(nanoToUsdInputString(nanoUsd));
}

/**
 * 将 NumericDraftInput 提交的有限非负浮点数规范化为十进制字符串（消除 `1e-7` 科学计数法与 IEEE-754 尾差）。
 */
export function usdNumberToCanonicalDecimal(usdValue: number): string {
  if (!isFiniteNonNegative(usdValue)) return "0";
  if (usdValue === 0) return "0";
  const fixed = usdValue.toFixed(9).replace(/\.?0+$/, "");
  return fixed.length > 0 ? fixed : "0";
}

/**
 * 严格通过 shared `parseUsdToNano` 将美元草稿（字符串或数值）精确转换为非负整数纳美元。
 */
export function parseUsdDraftToNano(draft: string | number): number | null {
  if (typeof draft === "number") {
    if (!isFiniteNonNegative(draft)) return null;
    const nano = parseUsdToNano(usdNumberToCanonicalDecimal(draft));
    return nano !== null && nano >= 0 ? nano : null;
  }
  const trimmed = draft.trim();
  if (trimmed.length === 0) return null;
  const nano = parseUsdToNano(trimmed);
  return nano !== null && nano >= 0 ? nano : null;
}

/**
 * 格式化每百万 Token 美元单价（保留 2–6 位有效小数，缺失值严格回退 "—"）。
 */
export function formatPricePer1mUsd(nanoPer1m: number | null | undefined): string {
  return formatNanoUsd(nanoPer1m, {
    minimumFractionDigits: 2,
    maximumFractionDigits: 6,
  });
}

/**
 * 按 modelId 稳定字典序排序（确保切换启用开关时行位置不跳动）。
 */
export function sortPricings(pricings: readonly ModelPricingDto[]): ModelPricingDto[] {
  return [...pricings].sort((a, b) => a.modelId.localeCompare(b.modelId));
}

export function summarizePricings(pricings: readonly ModelPricingDto[]): PricingCatalogSummary {
  let enabled = 0;
  for (const p of pricings) {
    if (p.enabled) enabled += 1;
  }
  return {
    total: pricings.length,
    enabled,
    disabled: pricings.length - enabled,
  };
}

/**
 * 按模型 ID / 显示名称搜索（忽略尾随空格）与启停状态筛选。
 */
export function filterPricings(
  pricings: readonly ModelPricingDto[],
  criteria: PricingFilterCriteria,
): ModelPricingDto[] {
  const q = criteria.query.trim().toLowerCase();
  const sorted = sortPricings(pricings);

  return sorted.filter((item) => {
    if (q) {
      const hitId = item.modelId.toLowerCase().includes(q);
      const hitName = item.displayName.toLowerCase().includes(q);
      if (!hitId && !hitName) return false;
    }
    if (criteria.status === "enabled") return item.enabled;
    if (criteria.status === "disabled") return !item.enabled;
    return true;
  });
}
