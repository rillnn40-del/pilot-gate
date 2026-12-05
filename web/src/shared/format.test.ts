import { afterEach, describe, expect, it, vi } from "vitest";

import { validateNumericDraftString } from "../components/ui/input";
import {
  ceilTokenCostNanoUsd,
  copyText,
  formatBrandWordmark,
  formatInteger,
  formatLatencyMs,
  formatNanoUsd,
  formatPercent,
  formatRelativeAge,
  formatShortcutKey,
  getClockOffsetMs,
  parseUsdToNano,
  recordServerTime,
  resetClockOffset,
  resolveAdminBasePath,
  resolveSiteName,
  resolveTurnstileSiteKey,
} from "./format";

describe("format.ts — 定点纳美元算术与缺失值安全格式化", () => {
  afterEach(() => {
    resetClockOffset();
    vi.restoreAllMocks();
  });

  it("使用定点整数格式化纳美元，缺失或非有限值一律返回 '—' 绝不产出 NaN", () => {
    expect(formatNanoUsd(null)).toBe("—");
    expect(formatNanoUsd(undefined)).toBe("—");
    expect(formatNanoUsd(Number.NaN)).toBe("—");
    expect(formatNanoUsd(Number.POSITIVE_INFINITY)).toBe("—");

    expect(formatNanoUsd(0)).toBe("$0.00");
    expect(formatNanoUsd(12_500_000_000)).toBe("$12.50");
    expect(formatNanoUsd(-3_250_000_000)).toBe("-$3.25");
    expect(formatNanoUsd(12_500_000_000, { signed: true })).toBe("+$12.50");
    // 微小单次请求扣费（如 45,600 nano-USD = $0.000046）自适应保留有效小数位而不被抹成 $0.00
    expect(formatNanoUsd(45_600, { maximumFractionDigits: 6 })).toBe("$0.000046");
    expect(formatNanoUsd(1, { maximumFractionDigits: 9 })).toBe("$0.000000001");
    // 亚分位极小负数四舍五入为 0 时严禁渲染为 "-$0.00"
    expect(formatNanoUsd(-1)).toBe("$0.00");
    expect(formatNanoUsd(-4_999_999)).toBe("$0.00");
  });

  it("parseUsdToNano 以纯字符串定点解析避免 IEEE-754 浮点误差，非法输入返回 null", () => {
    expect(parseUsdToNano("19.99")).toBe(19_990_000_000);
    expect(parseUsdToNano("0.000000001")).toBe(1);
    expect(parseUsdToNano("  42.5 ")).toBe(42_500_000_000);
    expect(parseUsdToNano("")).toBeNull();
    expect(parseUsdToNano("abc")).toBeNull();
    expect(parseUsdToNano("1.1234567891")).toBeNull();
  });

  it("ceilTokenCostNanoUsd 严格按整数向上取整（付费模型非零 token 至少扣 1 nano-USD）", () => {
    // 1 token * 1 nano/1M -> ceil(1 / 1_000_000) = 1 nano-USD
    expect(ceilTokenCostNanoUsd(1, 1)).toBe(1n);
    // 0 tokens -> 0
    expect(ceilTokenCostNanoUsd(0, 2_500_000_000)).toBe(0n);
    // 免费模型 (price = 0) -> 0
    expect(ceilTokenCostNanoUsd(5000, 0)).toBe(0n);
    // 精确整除不额外 +1: 1,000,000 tokens * $2.50/1M = 2_500_000_000 nano-USD
    expect(ceilTokenCostNanoUsd(1_000_000, 2_500_000_000)).toBe(2_500_000_000n);
    // 非整除向上取整: 3 tokens * $2.50/1M = 7.5e3 -> 7500 nano-USD; 1 token * 1_500_001 -> ceil(1.500001) = 2
    expect(ceilTokenCostNanoUsd(1, 1_500_001)).toBe(2n);
  });

  it("整数、百分比与延迟格式化在缺失/NaN 时统一返回 '—'", () => {
    expect(formatInteger(325_728)).toBe("325,728");
    expect(formatInteger(Number.NaN)).toBe("—");
    expect(formatInteger(null)).toBe("—");

    expect(formatPercent(46.42, 1)).toBe("46.4%");
    expect(formatPercent(undefined)).toBe("—");
    expect(formatPercent(Number.NaN)).toBe("—");

    expect(formatLatencyMs(686)).toBe("686ms");
    expect(formatLatencyMs(12_680)).toBe("12.7s");
    expect(formatLatencyMs(null)).toBe("—");
    expect(formatLatencyMs(-5)).toBe("—");
  });

  it("相对时间叠加服务端时钟偏移 serverNowMs - clientNowMs 并钳制非负，杜绝 '-4s ago'", () => {
    const serverNow = 1_764_842_400_000;
    // 客户端本地时钟慢了 10 秒
    const slowClientNow = serverNow - 10_000;
    recordServerTime(serverNow, slowClientNow);
    expect(getClockOffsetMs()).toBe(10_000);

    // 刚刚在服务端发生的事件（eventMs === serverNow）
    expect(formatRelativeAge(serverNow, slowClientNow)).toBe("刚刚");
    // 即便客户端时钟比服务端快或未同步偏移导致 eventMs 略大于校准时刻，也钳制为 0 -> '刚刚'
    expect(formatRelativeAge(serverNow + 4_000, serverNow, 0)).toBe("刚刚");
    // 5 分钟前
    expect(formatRelativeAge(serverNow - 5 * 60_000, slowClientNow)).toBe("5 分钟前");
    // 3 小时前
    expect(formatRelativeAge(serverNow - 3 * 3_600_000, slowClientNow)).toBe("3 小时前");
    // 2 天前
    expect(formatRelativeAge(serverNow - 2 * 86_400_000, slowClientNow)).toBe("2 天前");
    // 缺失值
    expect(formatRelativeAge(Number.NaN, slowClientNow)).toBe("—");
    expect(formatRelativeAge(null, slowClientNow)).toBe("—");
  });

  it("copyText 优先调用 navigator.clipboard，在非 HTTPS 或拒绝时平滑回退离屏 textarea", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    const okPrimary = await copyText("sk-pilot-test", {
      clipboard: { writeText },
    });
    expect(okPrimary).toBe(true);
    expect(writeText).toHaveBeenCalledWith("sk-pilot-test");

    // 模拟非 HTTPS 局域网无 clipboard API，走 execCommand 回退
    const execCommand = vi.fn().mockReturnValue(true);
    const fakeTextarea = {
      value: "",
      style: {} as Record<string, string>,
      setAttribute: vi.fn(),
      focus: vi.fn(),
      select: vi.fn(),
    };
    const appendChild = vi.fn();
    const removeChild = vi.fn();
    const okFallback = await copyText("sk-pilot-fallback", {
      clipboard: undefined,
      doc: {
        createElement: () => fakeTextarea,
        body: { appendChild, removeChild },
        execCommand,
      } as unknown as Document,
    });
    expect(okFallback).toBe(true);
    expect(execCommand).toHaveBeenCalledWith("copy");
    expect(removeChild).toHaveBeenCalledWith(fakeTextarea);
  });

  it("B6: copyText 在 Radix Modal Dialog 内降级复制时挂载至 dialog 容器以防焦点被抢并恢复原按钮焦点", async () => {
    const execCommand = vi.fn().mockReturnValue(true);
    const fakeTextarea = {
      value: "",
      style: {} as Record<string, string>,
      setAttribute: vi.fn(),
      focus: vi.fn(),
      select: vi.fn(),
    };
    const bodyAppend = vi.fn();
    const bodyRemove = vi.fn();
    const dialogAppend = vi.fn();
    const dialogRemove = vi.fn();
    const dialogContainer = {
      appendChild: dialogAppend,
      removeChild: dialogRemove,
    };
    const triggerFocus = vi.fn();
    const activeButton = {
      closest: vi.fn((selector: string) =>
        selector.includes('[role="dialog"]') ? dialogContainer : null,
      ),
      focus: triggerFocus,
    };

    const okModalCopy = await copyText("sk-pilot-modal-copy", {
      clipboard: undefined,
      doc: {
        activeElement: activeButton,
        createElement: () => fakeTextarea,
        body: { appendChild: bodyAppend, removeChild: bodyRemove },
        execCommand,
      } as unknown as Document,
    });

    expect(okModalCopy).toBe(true);
    expect(dialogAppend).toHaveBeenCalledWith(fakeTextarea);
    expect(dialogRemove).toHaveBeenCalledWith(fakeTextarea);
    expect(bodyAppend).not.toHaveBeenCalled();
    expect(bodyRemove).not.toHaveBeenCalled();
    expect(triggerFocus).toHaveBeenCalledWith({ preventScroll: true });
  });

  it("平台快捷键与动态管理端基路径读取符合规范", () => {
    expect(formatShortcutKey("K", "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)")).toBe("⌘K");
    expect(formatShortcutKey("K", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")).toBe("Ctrl K");

    // 未替换占位符时忽略 meta，回退 envBaseUrl -> /console
    expect(resolveAdminBasePath("__ADMIN_PATH__", "/console/")).toBe("/console");
    expect(resolveAdminBasePath("/custom-gate/", "/console/")).toBe("/custom-gate");
    expect(resolveAdminBasePath("", "/")).toBe("/console");

    // 动态站点名与 Turnstile Site Key 解析（忽略未替换占位符）
    expect(resolveSiteName("__SITE_NAME__", "")).toBe("Pilot Gate");
    expect(resolveSiteName("  Yuara API  ", "")).toBe("Yuara API");
    expect(resolveSiteName("", "Custom Gate")).toBe("Custom Gate");
    expect(formatBrandWordmark("Pilot Gate")).toBe("PILOT GATE");
    expect(formatBrandWordmark("Yuara API")).toBe("Yuara API");

    expect(resolveTurnstileSiteKey("__TURNSTILE_SITE_KEY__", "")).toBeNull();
    expect(resolveTurnstileSiteKey("   ", "")).toBeNull();
    expect(resolveTurnstileSiteKey(" 0x4AAAAAAA_TestKey ", "")).toBe("0x4AAAAAAA_TestKey");
    expect(resolveTurnstileSiteKey("", "0x4AAAAAAA_EnvKey")).toBe("0x4AAAAAAA_EnvKey");
  });

  it("W7: validateNumericDraftString 严格拦截空串、多小数点、越界与超长小数位，合法值精确返回", () => {
    expect(
      validateNumericDraftString("", { min: 0, max: 1_000_000, integer: false, maxDecimals: 9 }),
    ).toEqual({ ok: false });
    expect(
      validateNumericDraftString("2..50", { min: 0, max: 1_000_000, integer: false, maxDecimals: 9 }),
    ).toEqual({ ok: false });
    expect(
      validateNumericDraftString("-0.01", { min: 0, max: 1_000_000, integer: false, maxDecimals: 9 }),
    ).toEqual({ ok: false });
    expect(
      validateNumericDraftString("0.1234567899", {
        min: 0,
        max: 1_000_000,
        integer: false,
        maxDecimals: 9,
      }),
    ).toEqual({ ok: false });
    expect(
      validateNumericDraftString("0.15", {
        min: 0,
        max: 1_000_000,
        integer: false,
        maxDecimals: 9,
      }),
    ).toEqual({ ok: true, value: 0.15 });
  });
});
