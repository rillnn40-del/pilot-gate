import { describe, expect, it } from "vitest";

import type { ModelPricingDto } from "../../../shared/types";

import {
  filterPricings,
  formatPricePer1mUsd,
  nanoToUsdInputNumber,
  nanoToUsdInputString,
  parseUsdDraftToNano,
  sortPricings,
  summarizePricings,
  usdNumberToCanonicalDecimal,
} from "./model";

function makePricing(overrides: Partial<ModelPricingDto> = {}): ModelPricingDto {
  return {
    modelId: "gpt-4o-mini",
    displayName: "GPT-4o mini",
    inputNanoPer1m: 150_000_000,
    cachedInputNanoPer1m: null,
    outputNanoPer1m: 600_000_000,
    enabled: true,
    updatedAtMs: 1_764_842_400_000,
    ...overrides,
  };
}

describe("pricing domain model — 定点纳美元/USD 无损换算、格式化与筛选排序", () => {
  it("将纳美元无浮点误差转为 USD 编辑字符串与数值，并支持通过 parseUsdToNano 精确反向解析", () => {
    expect(nanoToUsdInputString(0)).toBe("0");
    expect(nanoToUsdInputString(150_000_000)).toBe("0.15");
    expect(nanoToUsdInputString(2_500_000_000)).toBe("2.5");
    expect(nanoToUsdInputString(19_990_000_000)).toBe("19.99");
    expect(nanoToUsdInputString(123)).toBe("0.000000123");

    expect(nanoToUsdInputNumber(150_000_000)).toBe(0.15);
    expect(nanoToUsdInputNumber(19_990_000_000)).toBe(19.99);

    // 验证 19.99 与极小值 1e-7 经 canonical decimal + parseUsdToNano 绝不产生 IEEE-754 尾数误差
    expect(usdNumberToCanonicalDecimal(19.99)).toBe("19.99");
    expect(usdNumberToCanonicalDecimal(1e-7)).toBe("0.0000001");
    expect(parseUsdDraftToNano(19.99)).toBe(19_990_000_000);
    expect(parseUsdDraftToNano(0.15)).toBe(150_000_000);
    expect(parseUsdDraftToNano("0.15")).toBe(150_000_000);
    expect(parseUsdDraftToNano("1e-7")).toBe(null);
    expect(parseUsdDraftToNano(1e-7)).toBe(100);
    expect(parseUsdDraftToNano(-1)).toBe(null);
    expect(parseUsdDraftToNano("")).toBe(null);
  });

  it("格式化每百万 Token USD 展示文案且缺失值回退 '—'", () => {
    expect(formatPricePer1mUsd(150_000_000)).toBe("$0.15");
    expect(formatPricePer1mUsd(2_190_000_000)).toBe("$2.19");
    expect(formatPricePer1mUsd(75_500_000)).toBe("$0.0755");
    expect(formatPricePer1mUsd(0)).toBe("$0.00");
    expect(formatPricePer1mUsd(Number.NaN)).toBe("—");
    expect(formatPricePer1mUsd(null)).toBe("—");
  });

  it("按 modelId 稳定字典序排序（启停切换不跳行）并支持搜索与状态筛选", () => {
    const items = [
      makePricing({ modelId: "gpt-4o", displayName: "GPT-4o", enabled: true }),
      makePricing({ modelId: "claude-3-7-sonnet", displayName: "Claude 3.7 Sonnet", enabled: false }),
      makePricing({ modelId: "deepseek-r1", displayName: "DeepSeek R1", enabled: true }),
    ];

    expect(sortPricings(items).map((p) => p.modelId)).toEqual([
      "claude-3-7-sonnet",
      "deepseek-r1",
      "gpt-4o",
    ]);

    const summary = summarizePricings(items);
    expect(summary).toEqual({ total: 3, enabled: 2, disabled: 1 });

    expect(filterPricings(items, { query: "  sonnet  ", status: "all" }).map((p) => p.modelId)).toEqual([
      "claude-3-7-sonnet",
    ]);
    expect(filterPricings(items, { query: "", status: "enabled" }).map((p) => p.modelId)).toEqual([
      "deepseek-r1",
      "gpt-4o",
    ]);
    expect(filterPricings(items, { query: "", status: "disabled" }).map((p) => p.modelId)).toEqual([
      "claude-3-7-sonnet",
    ]);
  });
});
