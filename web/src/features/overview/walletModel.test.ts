import { describe, expect, it } from "vitest";

import type {
  BootstrapResponse,
  RedeemResponse,
  WalletBucketDto,
  WalletOverviewResponse,
} from "@/shared/types";

import {
  buildWalletTrendSummary,
  computeWalletRemainingMeter,
  mergeRedeemIntoBootstrap,
  mergeRedeemIntoWalletOverview,
  normalizeRedeemCodeInput,
} from "./walletModel";

describe("walletModel pure calculations", () => {
  describe("computeWalletRemainingMeter", () => {
    it("returns null remainingPercent and unknown level when totalRedeemedNanoUsd is 0 or missing (never NaN)", () => {
      expect(computeWalletRemainingMeter(0, 0)).toEqual({
        remainingPercent: null,
        level: "unknown",
      });
      expect(computeWalletRemainingMeter(5_000_000_000, 0)).toEqual({
        remainingPercent: null,
        level: "unknown",
      });
      expect(computeWalletRemainingMeter(undefined, 10_000_000_000)).toEqual({
        remainingPercent: null,
        level: "unknown",
      });
      expect(computeWalletRemainingMeter(10_000_000_000, Number.NaN)).toEqual({
        remainingPercent: null,
        level: "unknown",
      });
    });

    it("computes exact fixed-point remaining percentage and threshold levels", () => {
      // 42.8 / 50 = 85.6% -> ok (> 30%)
      expect(computeWalletRemainingMeter(42_800_000_000, 50_000_000_000)).toEqual({
        remainingPercent: 85.6,
        level: "ok",
      });

      // 15 / 50 = 30% -> warn (<= 30% and > 10%)
      expect(computeWalletRemainingMeter(15_000_000_000, 50_000_000_000)).toEqual({
        remainingPercent: 30,
        level: "warn",
      });

      // 5 / 50 = 10% -> low (<= 10%)
      expect(computeWalletRemainingMeter(5_000_000_000, 50_000_000_000)).toEqual({
        remainingPercent: 10,
        level: "low",
      });

      // Tiny positive balance (1 nano-USD out of $10) stays > 0 so at least 1 cell lights up
      const tiny = computeWalletRemainingMeter(1, 10_000_000_000);
      expect(tiny.remainingPercent).toBeGreaterThan(0);
      expect(tiny.level).toBe("low");

      // Negative balance clamps to 0% and low
      expect(computeWalletRemainingMeter(-500, 10_000_000_000)).toEqual({
        remainingPercent: 0,
        level: "low",
      });

      // Balance exceeding redeemed (due to positive admin_adjust) clamps to 100%
      expect(computeWalletRemainingMeter(75_000_000_000, 50_000_000_000)).toEqual({
        remainingPercent: 100,
        level: "ok",
      });
    });
  });

  describe("normalizeRedeemCodeInput", () => {
    it("uppercases ASCII letters and strips all whitespace while keeping hyphens", () => {
      expect(normalizeRedeemCodeInput("  rdm-2026-abcd  ")).toBe("RDM-2026-ABCD");
      expect(normalizeRedeemCodeInput("pilot-gift-10usd\n")).toBe("PILOT-GIFT-10USD");
      expect(normalizeRedeemCodeInput(" rdm - 99 ")).toBe("RDM-99");
    });
  });

  describe("buildWalletTrendSummary", () => {
    const sampleBuckets: WalletBucketDto[] = [
      {
        bucketStartMs: 1_700_000_000_000,
        label: "12-01",
        spendNanoUsd: 1_200_000_000,
        requests: 20,
        failedRequests: 0,
      },
      {
        bucketStartMs: 1_700_086_400_000,
        label: "12-02",
        spendNanoUsd: 800_000_000,
        requests: 15,
        failedRequests: 3,
      },
    ];

    it("maps buckets by spend or requests and highlights buckets with failedRequests as err tone", () => {
      const spendView = buildWalletTrendSummary(sampleBuckets, "spend");
      expect(spendView.totalSpendNanoUsd).toBe(2_000_000_000);
      expect(spendView.totalRequests).toBe(35);
      expect(spendView.totalFailedRequests).toBe(3);
      expect(spendView.hasAnyActivity).toBe(true);
      expect(spendView.points[0]).toMatchObject({
        label: "12-01",
        value: 1_200_000_000,
        tone: "ok",
      });
      expect(spendView.points[1]).toMatchObject({
        label: "12-02",
        value: 800_000_000,
        tone: "err",
      });

      const reqView = buildWalletTrendSummary(sampleBuckets, "requests");
      expect(reqView.points.map((p) => p.value)).toEqual([20, 15]);
      expect(reqView.points[1]?.tone).toBe("err");
    });

    it("detects empty state when all buckets have zero spend and requests", () => {
      const zeroBuckets: WalletBucketDto[] = [
        { bucketStartMs: 1, label: "12-01", spendNanoUsd: 0, requests: 0, failedRequests: 0 },
      ];
      const summary = buildWalletTrendSummary(zeroBuckets, "spend");
      expect(summary.hasAnyActivity).toBe(false);
    });
  });

  describe("cache merge helpers after redeem", () => {
    const redeemRes: RedeemResponse = {
      serverNowMs: 1_764_850_000_000,
      redeemedNanoUsd: 10_000_000_000,
      balanceNanoUsd: 52_800_000_000,
      ledgerItem: {
        id: "led_new",
        kind: "redeem",
        deltaNanoUsd: 10_000_000_000,
        balanceAfterNanoUsd: 52_800_000_000,
        refId: "PILOT-GIFT-10USD",
        note: "兑换码核销",
        createdAtMs: 1_764_850_000_000,
      },
    };

    it("updates walletOverview balance, totalRedeemed, and prepends ledger entry without duplicates", () => {
      const prev: WalletOverviewResponse = {
        serverNowMs: 1_764_840_000_000,
        balanceNanoUsd: 42_800_000_000,
        totalRedeemedNanoUsd: 50_000_000_000,
        spend24hNanoUsd: 1_000_000_000,
        buckets: [],
        ledger: [
          {
            id: "led_old",
            kind: "redeem",
            deltaNanoUsd: 50_000_000_000,
            balanceAfterNanoUsd: 50_000_000_000,
            refId: "INIT",
            note: "init",
            createdAtMs: 1_764_800_000_000,
          },
        ],
      };

      const next = mergeRedeemIntoWalletOverview(prev, redeemRes);
      expect(next?.balanceNanoUsd).toBe(52_800_000_000);
      expect(next?.totalRedeemedNanoUsd).toBe(60_000_000_000);
      expect(next?.ledger.map((item) => item.id)).toEqual(["led_new", "led_old"]);

      // Idempotent if called twice with same ledger id
      const nextSameTotal: RedeemResponse = { ...redeemRes, redeemedNanoUsd: 0 };
      const again = mergeRedeemIntoWalletOverview(next, nextSameTotal);
      expect(again?.ledger.map((item) => item.id)).toEqual(["led_new", "led_old"]);
    });

    it("updates bootstrap summary balance immediately", () => {
      const boot: BootstrapResponse = {
        serverNowMs: 1_764_840_000_000,
        session: {
          userId: "usr_admin",
          email: "admin@pilot.local",
          displayName: "Admin",
          role: "admin",
          csrfToken: "csrf_1",
        },
        summary: {
          balanceNanoUsd: 42_800_000_000,
          todaySpendNanoUsd: 500_000_000,
          todayRequests: 12,
          activeKeysCount: 2,
          healthyChannelsCount: 2,
        },
        availableModels: [],
      };
      const updated = mergeRedeemIntoBootstrap(boot, redeemRes);
      expect(updated?.summary.balanceNanoUsd).toBe(52_800_000_000);
      expect(updated?.serverNowMs).toBe(1_764_850_000_000);
    });
  });
});
