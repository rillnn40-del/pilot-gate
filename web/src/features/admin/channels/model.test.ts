import { describe, expect, it } from "vitest";

import type { ChannelDto, ChannelKeyDto } from "../../../shared/types";

import {
  areModelMapsEqual,
  countDirtyFields,
  filterChannels,
  formatCooldownSec,
  formatPriorityCode,
  getCooldownRemainingSec,
  isKeyInCooldown,
  parseModelMapText,
  serializeModelMapText,
  shouldWarnMissingOpenAiV1Path,
  sortChannels,
  summarizeChannelHealth,
  summarizeChannelsFleet,
} from "./model";

function makeKey(overrides: Partial<ChannelKeyDto> = {}): ChannelKeyDto {
  return {
    id: "chk_1",
    label: "主力密钥 #1",
    keyMask: "sk-proj-88a...3f91",
    hasSecret: true,
    enabled: true,
    cooldownUntilMs: null,
    consecutiveFailures: 0,
    lastError: null,
    lastUsedAtMs: 1_700_000_000_000,
    createdAtMs: 1_700_000_000_000,
    ...overrides,
  };
}

function makeChannel(overrides: Partial<ChannelDto> = {}): ChannelDto {
  return {
    id: "ch_1",
    name: "OpenAI US-East 主力池",
    baseUrl: "https://api.openai.com/v1",
    upstreamProtocol: "openai",
    useOutboundProxy: true,
    priority: 1,
    weight: 100,
    enabled: true,
    injectIncludeUsage: true,
    modelMap: {
      "gpt-4o": "gpt-4o-2024-11-20",
    },
    timeoutMs: 30_000,
    version: 1,
    keys: [makeKey({ id: "chk_1" }), makeKey({ id: "chk_2", label: "备号 #2" })],
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_000,
    ...overrides,
  };
}

describe("channels domain model — 冷却计时、健康度聚合、优先级排序与 modelMap 解析序列化", () => {
  const NOW = 1_764_842_400_000;

  it("精确计算冷却状态与向上取整剩余秒数，已到期或异常值单调钳制为 0", () => {
    expect(isKeyInCooldown({ cooldownUntilMs: null }, NOW)).toBe(false);
    expect(isKeyInCooldown({ cooldownUntilMs: NOW }, NOW)).toBe(false);
    expect(isKeyInCooldown({ cooldownUntilMs: NOW - 5_000 }, NOW)).toBe(false);
    expect(isKeyInCooldown({ cooldownUntilMs: NOW + 1 }, NOW)).toBe(true);

    expect(getCooldownRemainingSec(null, NOW)).toBe(0);
    expect(getCooldownRemainingSec(NOW - 100, NOW)).toBe(0);
    expect(getCooldownRemainingSec(NOW + 150, NOW)).toBe(1);
    expect(getCooldownRemainingSec(NOW + 44_200, NOW)).toBe(45);

    expect(formatCooldownSec(null, NOW)).toBe("—");
    expect(formatCooldownSec(NOW - 1, NOW)).toBe("—");
    expect(formatCooldownSec(NOW + 45_000, NOW)).toBe("45s");
  });

  it("聚合单渠道号池健康计数（如 2/3 健康）与冷却异常列表", () => {
    const channel = makeChannel({
      keys: [
        makeKey({ id: "k_ok_1", enabled: true, cooldownUntilMs: null }),
        makeKey({ id: "k_ok_2", enabled: true, cooldownUntilMs: NOW - 1_000 }),
        makeKey({
          id: "k_cool",
          label: "限流退避号",
          enabled: true,
          cooldownUntilMs: NOW + 32_000,
          consecutiveFailures: 3,
          lastError: "Upstream 429 rate_limit_exceeded",
        }),
      ],
    });

    const summary = summarizeChannelHealth(channel, NOW);
    expect(summary.totalKeys).toBe(3);
    expect(summary.healthyKeys).toBe(2);
    expect(summary.coolingKeys).toBe(1);
    expect(summary.disabledKeys).toBe(0);
    expect(summary.healthRatioLabel).toBe("2/3 健康");
    expect(summary.isRoutable).toBe(true);
    expect(summary.coolingKeyItems.map((k) => k.id)).toEqual(["k_cool"]);

    // 停用渠道即使有健康 Key 也不参与路由
    const disabledSummary = summarizeChannelHealth({ ...channel, enabled: false }, NOW);
    expect(disabledSummary.healthyKeys).toBe(2);
    expect(disabledSummary.isRoutable).toBe(false);
  });

  it("聚合全局渠道舰队健康统计", () => {
    const channels = [
      makeChannel({
        id: "ch_a",
        enabled: true,
        keys: [
          makeKey({ id: "k1", enabled: true, cooldownUntilMs: null }),
          makeKey({ id: "k2", enabled: true, cooldownUntilMs: NOW + 15_000 }),
        ],
      }),
      makeChannel({
        id: "ch_b",
        enabled: false,
        keys: [makeKey({ id: "k3", enabled: true, cooldownUntilMs: null })],
      }),
    ];

    const fleet = summarizeChannelsFleet(channels, NOW);
    expect(fleet.totalChannels).toBe(2);
    expect(fleet.routableChannels).toBe(1);
    expect(fleet.totalKeys).toBe(3);
    expect(fleet.healthyKeys).toBe(2);
    expect(fleet.coolingKeys).toBe(1);
  });

  it("格式化优先级像素短码并按 priority ASC -> weight DESC 稳定排序（启停不跳位）", () => {
    expect(formatPriorityCode(1)).toBe("P1");
    expect(formatPriorityCode(2)).toBe("P2");
    expect(formatPriorityCode(0)).toBe("P1");

    const sorted = sortChannels([
      makeChannel({ id: "c_p2_low", priority: 2, weight: 50 }),
      makeChannel({ id: "c_p1_low", priority: 1, weight: 40, enabled: false }),
      makeChannel({ id: "c_p1_high", priority: 1, weight: 100, enabled: true }),
    ]);
    expect(sorted.map((c) => c.id)).toEqual(["c_p1_high", "c_p1_low", "c_p2_low"]);
  });

  it("支持按名称/URL/模型映射/掩码搜索（忽略尾随空格）与健康分段过滤", () => {
    const list = [
      makeChannel({
        id: "ch_healthy",
        name: "OpenAI Primary",
        baseUrl: "https://api.openai.com/v1",
        modelMap: { "gpt-4o": "gpt-4o-2024-11-20" },
        keys: [makeKey({ id: "k1", keyMask: "sk-oa...1111" })],
      }),
      makeChannel({
        id: "ch_cooling",
        name: "Anthropic Backup",
        baseUrl: "https://api.anthropic.com/v1",
        modelMap: { "claude-3-7-sonnet": "claude-3-7-sonnet-20250219" },
        keys: [makeKey({ id: "k2", cooldownUntilMs: NOW + 20_000 })],
      }),
      makeChannel({
        id: "ch_off",
        name: "Local Mock",
        baseUrl: "mock://deterministic",
        modelMap: {},
        enabled: false,
        keys: [],
      }),
    ];

    expect(filterChannels(list, { query: "  2024-11-20  ", status: "all" }, NOW).map((c) => c.id)).toEqual([
      "ch_healthy",
    ]);
    expect(filterChannels(list, { query: "sk-oa...1111 ", status: "all" }, NOW).map((c) => c.id)).toEqual([
      "ch_healthy",
    ]);
    expect(filterChannels(list, { query: "", status: "cooling" }, NOW).map((c) => c.id)).toEqual([
      "ch_cooling",
    ]);
    expect(filterChannels(list, { query: "", status: "disabled" }, NOW).map((c) => c.id)).toEqual([
      "ch_off",
    ]);
    expect(filterChannels(list, { query: "", status: "healthy" }, NOW).map((c) => c.id)).toEqual([
      "ch_healthy",
    ]);
  });

  it("序列化与解析 modelMap（兼容 '='、'->'、注释空行、带冒号模型名及 JSON 对象）", () => {
    const sample = {
      "gpt-4o": "gpt-4o-2024-11-20",
      "qwen2.5:7b": "ollama/qwen2.5:7b-instruct",
    };
    const text = serializeModelMapText(sample);
    expect(text).toBe("gpt-4o = gpt-4o-2024-11-20\nqwen2.5:7b = ollama/qwen2.5:7b-instruct");

    const parsed = parseModelMapText(`
      # 模型路由映射
      gpt-4o = gpt-4o-2024-11-20
      qwen2.5:7b -> ollama/qwen2.5:7b-instruct
    `);
    expect(parsed).toEqual({ ok: true, value: sample });
    expect(areModelMapsEqual(sample, parsed.ok ? parsed.value : {})).toBe(true);

    // JSON 粘贴兼容
    const fromJson = parseModelMapText('{"deepseek-r1": "deepseek-reasoner"}');
    expect(fromJson).toEqual({ ok: true, value: { "deepseek-r1": "deepseek-reasoner" } });

    // 空文本代表透传原模型名
    expect(parseModelMapText("   \n  ")).toEqual({ ok: true, value: {} });

    // 非法格式与重复键拒绝
    const badLine = parseModelMapText("gpt-4o-only-no-separator");
    expect(badLine.ok).toBe(false);

    const dupKey = parseModelMapText("gpt-4o = a\ngpt-4o = b");
    expect(dupKey.ok).toBe(false);
  });

  it("递归统计 react-hook-form dirtyFields 修改项数量", () => {
    expect(countDirtyFields({})).toBe(0);
    expect(
      countDirtyFields({
        name: true,
        baseUrl: false,
        priority: true,
        nested: { a: true, b: undefined },
      }),
    ).toBe(3);
  });

  it("仅在 OpenAI 协议且 Base URL 缺少路径时提示补充 /v1，Anthropic 与 mock:// 不误报", () => {
    expect(shouldWarnMissingOpenAiV1Path("openai", "https://api.openai.com")).toBe(true);
    expect(shouldWarnMissingOpenAiV1Path("openai", "https://api.openai.com/")).toBe(true);
    expect(shouldWarnMissingOpenAiV1Path("openai", "https://api.openai.com/v1")).toBe(false);
    expect(shouldWarnMissingOpenAiV1Path("openai", "mock://deterministic")).toBe(false);
    expect(shouldWarnMissingOpenAiV1Path("anthropic", "https://api.anthropic.com")).toBe(false);
  });
});
