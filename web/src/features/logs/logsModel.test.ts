import { describe, expect, it } from "vitest";

import type { AvailableModelDto, UsageLogDto } from "@/shared/types";

import {
  buildLogsUrlSearch,
  buildModelFilterOptions,
  computeDurationBarPercent,
  computeMaxVisibleDurationMs,
  hasActiveLogsFilter,
  mergeLogPages,
  parseLogsUrlSearch,
  resolveLogsEmptyKind,
  resolveLogStatusPresentation,
  toLogsApiQueryFilter,
} from "./logsModel";

function makeLog(overrides: Partial<UsageLogDto> & Pick<UsageLogDto, "id">): UsageLogDto {
  return {
    id: overrides.id,
    requestId: overrides.requestId ?? `req_${overrides.id}`,
    userId: overrides.userId ?? "usr_admin",
    virtualKeyId: overrides.virtualKeyId ?? "vk_prod_main",
    virtualKeyMask: overrides.virtualKeyMask ?? "sk-pilot-7f...9c1d",
    channelId: overrides.channelId ?? "ch_openai_primary",
    channelName: overrides.channelName ?? "OpenAI US-East 主力池",
    model: overrides.model ?? "gpt-4o-mini",
    isStream: overrides.isStream ?? true,
    statusCode: overrides.statusCode ?? 200,
    errorCode: overrides.errorCode ?? null,
    promptTokens: overrides.promptTokens ?? 120,
    cachedTokens: overrides.cachedTokens ?? 0,
    completionTokens: overrides.completionTokens ?? 240,
    isEstimatedUsage: overrides.isEstimatedUsage ?? false,
    costNanoUsd: overrides.costNanoUsd ?? 162_000,
    ttftMs: overrides.ttftMs === undefined ? 95 : overrides.ttftMs,
    durationMs: overrides.durationMs ?? 520,
    failoverAttempts: overrides.failoverAttempts ?? 0,
    createdAtMs: overrides.createdAtMs ?? 1_764_842_400_000,
  };
}

describe("logsModel pure calculations", () => {
  describe("duration relative mini-bar normalization", () => {
    it("normalizes positive durations with a strict 2% floor and caps at 100%", () => {
      const logs = [
        makeLog({ id: "l1", durationMs: 1 }),
        makeLog({ id: "l2", durationMs: 500 }),
        makeLog({ id: "l3", durationMs: 2_000 }),
      ];
      const maxMs = computeMaxVisibleDurationMs(logs);
      expect(maxMs).toBe(2_000);

      // 1 / 2000 = 0.05% -> floored to 2%
      expect(computeDurationBarPercent(1, maxMs)).toBe(2);
      expect(computeDurationBarPercent(500, maxMs)).toBe(25);
      expect(computeDurationBarPercent(2_000, maxMs)).toBe(100);
      expect(computeDurationBarPercent(2_500, maxMs)).toBe(100);
    });

    it("returns 0 and never produces NaN when all durations are 0 or non-finite", () => {
      const zeroLogs = [
        makeLog({ id: "z1", durationMs: 0 }),
        makeLog({ id: "z2", durationMs: 0 }),
      ];
      const maxMs = computeMaxVisibleDurationMs(zeroLogs);
      expect(maxMs).toBe(0);

      expect(computeDurationBarPercent(0, maxMs)).toBe(0);
      expect(computeDurationBarPercent(100, 0)).toBe(0);
      expect(computeDurationBarPercent(Number.NaN, 1_000)).toBe(0);
      expect(computeDurationBarPercent(-25, 1_000)).toBe(0);
      expect(Number.isNaN(computeDurationBarPercent(0, 0))).toBe(false);
    });
  });

  describe("model filter retention protection (滞留保护)", () => {
    const availableModels: AvailableModelDto[] = [
      {
        modelId: "gpt-4o",
        displayName: "GPT-4o",
        inputNanoPer1m: 2_500_000_000,
        cachedInputNanoPer1m: 1_250_000_000,
        outputNanoPer1m: 10_000_000_000,
      },
      {
        modelId: "gpt-4o-mini",
        displayName: "GPT-4o mini",
        inputNanoPer1m: 150_000_000,
        cachedInputNanoPer1m: 75_000_000,
        outputNanoPer1m: 600_000_000,
      },
    ];

    it("pins the selected model at the top when log rotation removes it from visible logs", () => {
      const visibleLogs = [makeLog({ id: "l1", model: "gpt-4o-mini" })];

      // Case 1: Model completely absent from both visibleLogs and availableModels
      const optionsMissingEverywhere = buildModelFilterOptions({
        availableModels,
        visibleLogs,
        selectedModel: "claude-3-5-haiku-legacy",
      });
      expect(optionsMissingEverywhere[0]).toEqual({
        value: "claude-3-5-haiku-legacy",
        label: "claude-3-5-haiku-legacy（当前筛选 · 滞留保留）",
        isRetained: true,
      });
      expect(optionsMissingEverywhere.map((o) => o.value)).toEqual([
        "claude-3-5-haiku-legacy",
        "gpt-4o-mini",
        "gpt-4o",
      ]);

      // Case 2: Model rotated out of visibleLogs even if still configured in availableModels
      const optionsRotatedFromLogs = buildModelFilterOptions({
        availableModels,
        visibleLogs,
        selectedModel: "gpt-4o",
      });
      expect(optionsRotatedFromLogs[0]?.value).toBe("gpt-4o");
      expect(optionsRotatedFromLogs[0]?.isRetained).toBe(true);
      expect(optionsRotatedFromLogs.filter((o) => o.value === "gpt-4o")).toHaveLength(1);
    });

    it("does not mark selected model as retained when it is present in visible logs", () => {
      const visibleLogs = [
        makeLog({ id: "l1", model: "gpt-4o" }),
        makeLog({ id: "l2", model: "deepseek-r1" }),
      ];
      const options = buildModelFilterOptions({
        availableModels,
        visibleLogs,
        selectedModel: "deepseek-r1",
      });

      const matched = options.find((o) => o.value === "deepseek-r1");
      expect(matched?.isRetained).toBe(false);
      expect(options.every((o) => !o.isRetained)).toBe(true);
    });
  });

  describe("URL search sync (trailing space preservation + queryKey trim + RBAC scope)", () => {
    it("preserves trailing spaces in URL q while trimming q for queryKeys", () => {
      const nextSearch = buildLogsUrlSearch(
        "?__scenario=dense",
        { q: "gpt-4o ", status: "error", model: "gpt-4o", scope: "all" },
        true,
      );
      const parsed = parseLogsUrlSearch(`?${nextSearch}`, true);

      expect(parsed).toEqual({
        q: "gpt-4o ",
        status: "error",
        model: "gpt-4o",
        scope: "all",
      });
      expect(new URLSearchParams(nextSearch).get("__scenario")).toBe("dense");

      const apiFilter = toLogsApiQueryFilter(parsed, true, 50);
      expect(apiFilter).toEqual({
        q: "gpt-4o",
        status: "error",
        model: "gpt-4o",
        scope: "all",
        limit: 50,
      });
    });

    it("clamps non-admin scope to mine and omits default URL params cleanly", () => {
      const parsedForTenant = parseLogsUrlSearch("?q=   &status=invalid&scope=all", false);
      expect(parsedForTenant).toEqual({
        q: "   ",
        status: "all",
        model: "",
        scope: "mine",
      });
      expect(hasActiveLogsFilter(parsedForTenant)).toBe(false);
      expect(toLogsApiQueryFilter(parsedForTenant, false)).toEqual({
        status: "all",
        scope: "mine",
        limit: 50,
      });

      const clearedSearch = buildLogsUrlSearch(
        "?__scenario=default&q=abc&status=ok&model=gpt-4o&scope=all",
        { q: "", status: "all", model: "", scope: "mine" },
        false,
      );
      expect(clearedSearch).toBe("__scenario=default");
    });
  });

  describe("keyset page merging and empty state classification", () => {
    it("deduplicates by id and keeps strict (createdAtMs DESC, id DESC) order", () => {
      const head = [
        makeLog({ id: "ulg_0004", createdAtMs: 2_000 }),
        makeLog({ id: "ulg_0003", createdAtMs: 1_500, durationMs: 888 }),
      ];
      const appended = [
        makeLog({ id: "ulg_0003", createdAtMs: 1_500, durationMs: 700 }),
        makeLog({ id: "ulg_0002", createdAtMs: 1_500 }),
        makeLog({ id: "ulg_0001", createdAtMs: 1_000 }),
      ];

      const merged = mergeLogPages(head, appended);
      expect(merged.map((item) => item.id)).toEqual([
        "ulg_0004",
        "ulg_0003",
        "ulg_0002",
        "ulg_0001",
      ]);
      // Fresh head snapshot wins on duplicate id
      expect(merged[1]?.durationMs).toBe(888);
    });

    it("distinguishes none, empty, and filtered-empty accurately", () => {
      expect(
        resolveLogsEmptyKind({ itemCount: 3, hasActiveFilter: true, todayRequests: 10 }),
      ).toBe("none");
      expect(
        resolveLogsEmptyKind({ itemCount: 0, hasActiveFilter: false, todayRequests: 0 }),
      ).toBe("empty");
      expect(
        resolveLogsEmptyKind({ itemCount: 0, hasActiveFilter: true, todayRequests: 0 }),
      ).toBe("filtered-empty");
      expect(
        resolveLogsEmptyKind({ itemCount: 0, hasActiveFilter: false, todayRequests: 14 }),
      ).toBe("filtered-empty");
    });

    it("maps HTTP status codes to semantic presentation", () => {
      expect(resolveLogStatusPresentation(200, null)).toEqual({
        isError: false,
        badgeVariant: "ok",
        statusLabel: "200 OK",
      });
      expect(resolveLogStatusPresentation(429, "RATE_LIMITED")).toEqual({
        isError: true,
        badgeVariant: "warn",
        statusLabel: "429",
      });
      expect(resolveLogStatusPresentation(502, "UPSTREAM_ERROR")).toEqual({
        isError: true,
        badgeVariant: "err",
        statusLabel: "502",
      });
    });
  });
});
