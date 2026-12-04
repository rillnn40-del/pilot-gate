import { describe, expect, it } from "vitest";

import type { VirtualKeyDto } from "../../shared/types";

import {
  computeKeyQuotaUsage,
  countKeysByStatus,
  diffKeyEditDraft,
  filterVirtualKeys,
  nanoToUsdNumber,
  resolveKeyExpirationState,
  resolveKeyPrimaryStatus,
  summarizeKeyConflictDiff,
  toKeyEditDraft,
  toUpdateKeyPayload,
  usdNumberToNano,
} from "./keysModel";

const BASE_NOW_MS = 1_765_000_000_000;

function makeKey(overrides: Partial<VirtualKeyDto> = {}): VirtualKeyDto {
  return {
    id: "vk_test_01",
    name: "主力研发网关 Key",
    keyMask: "sk-pilot-7f...9c1d",
    enabled: true,
    rpmLimit: 240,
    quotaLimitNanoUsd: 50_000_000_000,
    quotaUsedNanoUsd: 7_200_000_000,
    allowedModels: ["gpt-4o", "gpt-4o-mini"],
    expiresAtMs: null,
    version: 1,
    lastUsedAtMs: BASE_NOW_MS - 30_000,
    createdAtMs: BASE_NOW_MS - 86_400_000,
    updatedAtMs: BASE_NOW_MS - 3_600_000,
    ...overrides,
  };
}

describe("keysModel — 配额使用率与无上限安全占位计算", () => {
  it("无上限 (null / undefined / 非有限值) 返回 null 与 '—'，绝不产出 NaN", () => {
    const unlimited = computeKeyQuotaUsage(7_200_000_000, null);
    expect(unlimited.hasLimit).toBe(false);
    expect(unlimited.usedPercent).toBeNull();
    expect(unlimited.usedPercentLabel).toBe("—");
    expect(unlimited.remainingNanoUsd).toBeNull();
    expect(unlimited.level).toBe("unlimited");
    expect(Number.isNaN(unlimited.usedPercent)).toBe(false);

    const nanInput = computeKeyQuotaUsage(Number.NaN, Number.NaN);
    expect(nanInput.hasLimit).toBe(false);
    expect(nanInput.usedPercent).toBeNull();
    expect(nanInput.usedPercentLabel).toBe("—");
  });

  it("配额上限为 0 时防除零 NaN，直接判定为 100% 已耗尽并触发错误阈值色", () => {
    const zeroCap = computeKeyQuotaUsage(0, 0);
    expect(zeroCap.hasLimit).toBe(true);
    expect(zeroCap.usedPercent).toBe(100);
    expect(zeroCap.usedPercentLabel).toBe("100.0%");
    expect(zeroCap.remainingNanoUsd).toBe(0);
    expect(zeroCap.level).toBe("exhausted");
    expect(zeroCap.meterLowAt).toBe(100);
  });

  it("常规、预警 (>=80%)、告急 (>=95%) 与超额 (>=100%) 按 BigInt 精确计算剩余额度与阈值", () => {
    const normal = computeKeyQuotaUsage(7_200_000_000, 50_000_000_000);
    expect(normal.hasLimit).toBe(true);
    expect(normal.usedPercent).toBe(14.4);
    expect(normal.usedPercentLabel).toBe("14.4%");
    expect(normal.remainingNanoUsd).toBe(42_800_000_000);
    expect(normal.level).toBe("ok");
    expect(normal.meterWarnAt).toBeNull();
    expect(normal.meterLowAt).toBeNull();

    const warn = computeKeyQuotaUsage(8_500_000_000, 10_000_000_000);
    expect(warn.usedPercent).toBe(85);
    expect(warn.level).toBe("warn");
    expect(warn.meterWarnAt).toBe(100);
    expect(warn.meterLowAt).toBeNull();

    const critical = computeKeyQuotaUsage(9_600_000_000, 10_000_000_000);
    expect(critical.usedPercent).toBe(96);
    expect(critical.level).toBe("critical");
    expect(critical.meterLowAt).toBe(100);

    const over = computeKeyQuotaUsage(12_000_000_000, 10_000_000_000);
    expect(over.usedPercent).toBe(100);
    expect(over.remainingNanoUsd).toBe(0);
    expect(over.level).toBe("exhausted");
  });

  it("极微小正数消耗 (1 nano-USD) 仍给出正百分比以点亮至少 1 格像素条", () => {
    const tiny = computeKeyQuotaUsage(1, 50_000_000_000);
    expect(tiny.usedPercent).toBeGreaterThan(0);
    expect(tiny.remainingNanoUsd).toBe(49_999_999_999);
  });

  it("美元数值转纳美元采用定点十进制字符串解析，消除 19.99 * 1e9 浮点漂移", () => {
    expect(usdNumberToNano(19.99)).toBe(19_990_000_000);
    expect(usdNumberToNano(0.1 + 0.2)).toBe(300_000_000);
  });
});

describe("keysModel — 过期状态、主状态徽标与列表双空态筛选", () => {
  it("准确区分永不过期、充裕、72h 内即将过期与已过期", () => {
    expect(resolveKeyExpirationState(null, BASE_NOW_MS)).toMatchObject({
      state: "never",
      isExpired: false,
      label: "永不过期",
    });

    expect(resolveKeyExpirationState(BASE_NOW_MS - 1, BASE_NOW_MS)).toMatchObject({
      state: "expired",
      isExpired: true,
      label: "已过期",
    });

    const soon = resolveKeyExpirationState(BASE_NOW_MS + 12 * 3_600_000, BASE_NOW_MS);
    expect(soon.state).toBe("expiring_soon");
    expect(soon.isExpiringSoon).toBe(true);
    expect(soon.label).toContain("小时后过期");

    const valid = resolveKeyExpirationState(BASE_NOW_MS + 10 * 86_400_000, BASE_NOW_MS);
    expect(valid.state).toBe("valid");
    expect(valid.isExpired).toBe(false);
  });

  it("主状态优先级：已停用 > 已过期 > 配额耗尽 > 预警 > 启用中", () => {
    expect(
      resolveKeyPrimaryStatus(
        makeKey({ enabled: false, expiresAtMs: BASE_NOW_MS - 5000 }),
        BASE_NOW_MS,
      ).status,
    ).toBe("disabled");

    expect(
      resolveKeyPrimaryStatus(
        makeKey({ enabled: true, expiresAtMs: BASE_NOW_MS - 5000 }),
        BASE_NOW_MS,
      ).status,
    ).toBe("expired");

    expect(
      resolveKeyPrimaryStatus(
        makeKey({ enabled: true, quotaLimitNanoUsd: 1000, quotaUsedNanoUsd: 1000 }),
        BASE_NOW_MS,
      ).status,
    ).toBe("exhausted");

    expect(resolveKeyPrimaryStatus(makeKey(), BASE_NOW_MS).status).toBe("active");
  });

  it("筛选支持尾随空格保留后 trim 匹配，并严格区分 empty 与 filtered-empty", () => {
    const emptyRes = filterVirtualKeys([], { query: "", status: "all" }, BASE_NOW_MS);
    expect(emptyRes.emptyKind).toBe("empty");
    expect(emptyRes.items).toHaveLength(0);

    const k1 = makeKey({ id: "k1", name: "生产网关", enabled: true });
    const k2 = makeKey({ id: "k2", name: "停用测试", enabled: false });
    const k3 = makeKey({ id: "k3", name: "过期凭证", enabled: true, expiresAtMs: BASE_NOW_MS - 100 });
    const list = [k1, k2, k3];

    const counts = countKeysByStatus(list, BASE_NOW_MS);
    expect(counts).toEqual({ all: 3, active: 1, disabled: 1, expired: 1 });

    // 带尾随空格的检索词正常 trim 匹配
    const hit = filterVirtualKeys(list, { query: "生产网关   ", status: "all" }, BASE_NOW_MS);
    expect(hit.emptyKind).toBe("none");
    expect(hit.items.map((i) => i.id)).toEqual(["k1"]);

    // 有基础数据但无匹配 -> filtered-empty
    const miss = filterVirtualKeys(list, { query: "不存在的关键词", status: "all" }, BASE_NOW_MS);
    expect(miss.emptyKind).toBe("filtered-empty");
    expect(miss.items).toHaveLength(0);
  });
});

describe("keysModel — 编辑表单脏字段比对、更新载荷生成与 412 冲突差异摘要", () => {
  it("初始草稿与含毫秒过期时间的服务端实体比对为 0 脏项，修改后精确统计脏字段", () => {
    const serverKey = makeKey({
      expiresAtMs: BASE_NOW_MS + 14 * 86_400_000 + 37_412,
    });
    const initialDraft = toKeyEditDraft(serverKey);
    const cleanDiff = diffKeyEditDraft(initialDraft, serverKey);
    expect(cleanDiff.isDirty).toBe(false);
    expect(cleanDiff.dirtyCount).toBe(0);

    const editedDraft = {
      ...initialDraft,
      name: "主力研发网关 Key v2",
      rpmLimit: 600,
      allowedModels: ["gpt-4o-mini", "gpt-4o"], // 顺序不同但集合一致不计脏
    };
    const dirtyDiff = diffKeyEditDraft(editedDraft, serverKey);
    expect(dirtyDiff.isDirty).toBe(true);
    expect(dirtyDiff.dirtyCount).toBe(2);
    expect(dirtyDiff.dirtyFields.has("name")).toBe(true);
    expect(dirtyDiff.dirtyFields.has("rpmLimit")).toBe(true);
    expect(dirtyDiff.dirtyFields.has("allowedModels")).toBe(false);

    // 未触碰 expiresAtInput 时保持原 expiresAtMs 不发生分钟截断漂移
    const payload = toUpdateKeyPayload(editedDraft, serverKey, 5);
    expect(payload.expectedVersion).toBe(5);
    expect(payload.name).toBe("主力研发网关 Key v2");
    expect(payload.rpmLimit).toBe(600);
    expect(payload.expiresAtMs).toBe(serverKey.expiresAtMs);
  });

  it("412 冲突摘要准确列出服务端最新字段与本地草稿的差异对比", () => {
    const baseKey = makeKey({ version: 1, name: "旧名称", rpmLimit: 240 });
    const draft = {
      ...toKeyEditDraft(baseKey),
      name: "我的本地草稿名",
      rpmLimit: 360,
    };
    const latestServerKey = makeKey({
      version: 2,
      name: "其他管理员改的名",
      rpmLimit: 900,
      quotaLimitNanoUsd: null,
    });

    const summary = summarizeKeyConflictDiff(draft, baseKey, latestServerKey);
    expect(summary.baseVersion).toBe(1);
    expect(summary.latestVersion).toBe(2);
    expect(summary.items.length).toBeGreaterThanOrEqual(3);
    expect(summary.items.some((item) => item.field === "name" && item.serverValue.includes("其他管理员改的名"))).toBe(true);
    expect(summary.items.some((item) => item.field === "rpmLimit" && item.serverValue.includes("900"))).toBe(true);
    expect(summary.items.some((item) => item.field === "quotaLimit" && item.serverValue.includes("无上限"))).toBe(true);
  });

  it("W7: nanoToUsdNumber 支持 $0 零配额子密钥（0 精确返回 0 而非回退默认 $10）", () => {
    expect(nanoToUsdNumber(0)).toBe(0);
    const zeroLimitKey = makeKey({ quotaLimitNanoUsd: 0 });
    expect(toKeyEditDraft(zeroLimitKey).hasQuotaLimit).toBe(true);
    expect(toKeyEditDraft(zeroLimitKey).quotaLimitUsd).toBe(0);
  });
});
