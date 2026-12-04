import type {
  BootstrapResponse,
  LedgerKind,
  RedeemResponse,
  WalletBucketDto,
  WalletOverviewResponse,
} from "@/shared/types";

export type BalanceMeterLevel = "ok" | "warn" | "low" | "unknown";
export type SpendTrendMetric = "spend" | "requests";
export type LedgerKindFilter = "all" | LedgerKind;

export interface BalanceMeterState {
  remainingPercent: number | null;
  level: BalanceMeterLevel;
}

export interface TrendBarItem {
  label: string;
  value: number;
  tone: "ok" | "err" | "muted";
  spendNanoUsd: number;
  requests: number;
  failedRequests: number;
  bucketStartMs: number;
}

export interface TrendSummary {
  points: TrendBarItem[];
  totalSpendNanoUsd: number;
  totalRequests: number;
  totalFailedRequests: number;
  hasAnyActivity: boolean;
}

function isFiniteNumber(val: unknown): val is number {
  return typeof val === "number" && Number.isFinite(val);
}

/**
 * 纯 BigInt 定点计算可用余额占累计核销充值的剩余水位比例（AGENTS.md 硬不变量 #1 + L2 禁 NaN）：
 * - 当累计充值 <= 0 或任一参数非有限数时，返回 remainingPercent: null，驱动 UI 显示 "—" 与 0 格点亮；
 * - 正数微余额保底 0.01% 确保 32 格进度条至少点亮 1 格；
 * - 阈值采用纯整数交叉相乘判定：<= 10% 为 low，<= 30% 为 warn。
 */
export function computeWalletRemainingMeter(
  balanceNanoUsd: number | null | undefined,
  totalRedeemedNanoUsd: number | null | undefined,
): BalanceMeterState {
  if (
    !isFiniteNumber(balanceNanoUsd) ||
    !isFiniteNumber(totalRedeemedNanoUsd) ||
    totalRedeemedNanoUsd <= 0
  ) {
    return { remainingPercent: null, level: "unknown" };
  }

  const bal = BigInt(Math.trunc(balanceNanoUsd));
  const redeemed = BigInt(Math.trunc(totalRedeemedNanoUsd));
  if (redeemed <= 0n) {
    return { remainingPercent: null, level: "unknown" };
  }

  if (bal <= 0n) {
    return { remainingPercent: 0, level: "low" };
  }

  if (bal >= redeemed) {
    return { remainingPercent: 100, level: "ok" };
  }

  const rawBasisPoints = (bal * 10_000n) / redeemed;
  const safeBasisPoints = rawBasisPoints === 0n ? 1n : rawBasisPoints;
  const remainingPercent = Number(safeBasisPoints) / 100;

  const lhs = bal * 100n;
  const level: BalanceMeterLevel =
    lhs <= redeemed * 10n ? "low" : lhs <= redeemed * 30n ? "warn" : "ok";

  return { remainingPercent, level };
}

/**
 * 规范化用户输入的兑换码：去除全部空白并将 ASCII 字母转为大写。
 */
export function normalizeRedeemCodeInput(raw: string): string {
  return raw.replace(/\s+/g, "").toUpperCase();
}

/**
 * 将后端返回的 14 桶趋势转换为 PixelBars 数据序列与汇总读数。
 */
export function buildWalletTrendSummary(
  buckets: readonly WalletBucketDto[] | undefined,
  metric: SpendTrendMetric,
): TrendSummary {
  if (!buckets || buckets.length === 0) {
    return {
      points: [],
      totalSpendNanoUsd: 0,
      totalRequests: 0,
      totalFailedRequests: 0,
      hasAnyActivity: false,
    };
  }

  let spendSumBig = 0n;
  let totalRequests = 0;
  let totalFailedRequests = 0;

  const points: TrendBarItem[] = buckets.map((bucket) => {
    const spend = isFiniteNumber(bucket.spendNanoUsd) ? Math.max(0, Math.trunc(bucket.spendNanoUsd)) : 0;
    const requests = isFiniteNumber(bucket.requests) ? Math.max(0, Math.trunc(bucket.requests)) : 0;
    const failed = isFiniteNumber(bucket.failedRequests)
      ? Math.max(0, Math.trunc(bucket.failedRequests))
      : 0;

    spendSumBig += BigInt(spend);
    totalRequests += requests;
    totalFailedRequests += failed;

    return {
      label: bucket.label,
      value: metric === "spend" ? spend : requests,
      tone: failed > 0 ? "err" : "ok",
      spendNanoUsd: spend,
      requests,
      failedRequests: failed,
      bucketStartMs: bucket.bucketStartMs,
    };
  });

  return {
    points,
    totalSpendNanoUsd: Number(spendSumBig),
    totalRequests,
    totalFailedRequests,
    hasAnyActivity: spendSumBig > 0n || totalRequests > 0,
  };
}

/**
 * 兑换码核销成功后立即局部合并更新 walletOverview 缓存（零浮点加减）。
 */
export function mergeRedeemIntoWalletOverview(
  prev: WalletOverviewResponse | undefined,
  redeem: RedeemResponse,
): WalletOverviewResponse | undefined {
  if (!prev) return undefined;

  const nextTotalRedeemed = Number(
    BigInt(Math.trunc(prev.totalRedeemedNanoUsd)) + BigInt(Math.trunc(redeem.redeemedNanoUsd)),
  );
  const filteredLedger = prev.ledger.filter((entry) => entry.id !== redeem.ledgerItem.id);

  return {
    ...prev,
    serverNowMs: redeem.serverNowMs,
    balanceNanoUsd: redeem.balanceNanoUsd,
    totalRedeemedNanoUsd: nextTotalRedeemed,
    ledger: [redeem.ledgerItem, ...filteredLedger],
  };
}

/**
 * 兑换码核销成功后同步更新常驻壳层 bootstrap 余额摘要。
 */
export function mergeRedeemIntoBootstrap(
  prev: BootstrapResponse | undefined,
  redeem: RedeemResponse,
): BootstrapResponse | undefined {
  if (!prev) return undefined;
  return {
    ...prev,
    serverNowMs: redeem.serverNowMs,
    summary: {
      ...prev.summary,
      balanceNanoUsd: redeem.balanceNanoUsd,
    },
  };
}
