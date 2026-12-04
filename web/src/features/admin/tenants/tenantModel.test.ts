import { describe, expect, it } from "vitest";

import type { AdminUserDto, InviteCodeDto, RedemptionCodeDto } from "@/shared/types";

import {
  filterTenants,
  formatBatchCodesClipboardText,
  generateStrongPassword,
  matchesVoucherStatusFilter,
  paginateItems,
  parseOptionalExpiresInDays,
  parsePositiveUsdFaceValue,
  parseSignedUsdAdjustment,
  resolveInviteLifecycle,
  resolveRedemptionLifecycle,
} from "./tenantModel";

describe("tenantModel pure functions", () => {
  describe("parseSignedUsdAdjustment", () => {
    it("parses positive and negative USD strings into exact integer nano-USD without float drift", () => {
      const pos = parseSignedUsdAdjustment("+19.99", 10_000_000_000);
      expect(pos).toEqual({
        ok: true,
        deltaNanoUsd: 19_990_000_000,
        projectedBalanceNanoUsd: 29_990_000_000,
      });

      const neg = parseSignedUsdAdjustment("-5.25", 15_250_000_000);
      expect(neg).toEqual({
        ok: true,
        deltaNanoUsd: -5_250_000_000,
        projectedBalanceNanoUsd: 10_000_000_000,
      });

      const implicitPlus = parseSignedUsdAdjustment(" 0.125 ", 0);
      expect(implicitPlus).toEqual({
        ok: true,
        deltaNanoUsd: 125_000_000,
        projectedBalanceNanoUsd: 125_000_000,
      });
    });

    it("rejects empty, half-typed, zero, or malformed USD adjustment drafts", () => {
      expect(parseSignedUsdAdjustment("", 10_000_000_000).ok).toBe(false);
      expect(parseSignedUsdAdjustment("-", 10_000_000_000).ok).toBe(false);
      expect(parseSignedUsdAdjustment("12.", 10_000_000_000).ok).toBe(false);
      expect(parseSignedUsdAdjustment("0", 10_000_000_000).ok).toBe(false);
      expect(parseSignedUsdAdjustment("-0.00", 10_000_000_000).ok).toBe(false);
      expect(parseSignedUsdAdjustment("abc", 10_000_000_000).ok).toBe(false);
    });
  });

  describe("parsePositiveUsdFaceValue & parseOptionalExpiresInDays", () => {
    it("validates positive voucher face value in USD", () => {
      expect(parsePositiveUsdFaceValue("10")).toEqual({
        ok: true,
        amountNanoUsd: 10_000_000_000,
      });
      expect(parsePositiveUsdFaceValue("0.50")).toEqual({
        ok: true,
        amountNanoUsd: 500_000_000,
      });
      expect(parsePositiveUsdFaceValue("0").ok).toBe(false);
      expect(parsePositiveUsdFaceValue("-5").ok).toBe(false);
    });

    it("parses optional expiration days (blank means never expires)", () => {
      expect(parseOptionalExpiresInDays("  ")).toEqual({
        ok: true,
        expiresInDays: undefined,
      });
      expect(parseOptionalExpiresInDays("30")).toEqual({
        ok: true,
        expiresInDays: 30,
      });
      expect(parseOptionalExpiresInDays("0").ok).toBe(false);
      expect(parseOptionalExpiresInDays("3651").ok).toBe(false);
    });
  });

  describe("formatBatchCodesClipboardText", () => {
    it("joins non-empty voucher codes with newline for bulk copy", () => {
      expect(
        formatBatchCodesClipboardText([
          { code: "PILOT-GIFT-01" },
          { code: "PILOT-GIFT-02" },
          { code: "  " },
        ]),
      ).toBe("PILOT-GIFT-01\nPILOT-GIFT-02");
      expect(formatBatchCodesClipboardText([])).toBe("");
    });
  });

  describe("voucher lifecycle and tenant filtering", () => {
    it("distinguishes unused, used, and expired invite & redemption codes", () => {
      const now = 1_700_000_000_000;
      const unusedInvite: InviteCodeDto = {
        code: "INV-1",
        note: "",
        createdBy: "usr_admin",
        usedBy: null,
        usedAtMs: null,
        revokedAtMs: null,
        expiresAtMs: now + 60_000,
        createdAtMs: now - 60_000,
      };
      const expiredInvite: InviteCodeDto = { ...unusedInvite, expiresAtMs: now };
      const revokedInvite: InviteCodeDto = { ...unusedInvite, revokedAtMs: now - 5 };
      const usedInvite: InviteCodeDto = { ...expiredInvite, usedBy: "usr_alice", usedAtMs: now - 10 };

      expect(resolveInviteLifecycle(unusedInvite, now)).toBe("unused");
      expect(resolveInviteLifecycle(expiredInvite, now)).toBe("expired");
      expect(resolveInviteLifecycle(revokedInvite, now)).toBe("revoked");
      expect(resolveInviteLifecycle(usedInvite, now)).toBe("used");
      expect(matchesVoucherStatusFilter("revoked", "revoked")).toBe(true);
      expect(matchesVoucherStatusFilter("revoked", "unused")).toBe(false);

      const rdm: RedemptionCodeDto = {
        code: "RDM-1",
        amountNanoUsd: 10_000_000_000,
        batchTag: "Q4",
        createdBy: "usr_admin",
        redeemedBy: "usr_alice",
        redeemedAtMs: now - 100,
        revokedAtMs: null,
        expiresAtMs: null,
        createdAtMs: now - 1000,
      };
      expect(resolveRedemptionLifecycle(rdm, now)).toBe("used");
      expect(resolveRedemptionLifecycle({ ...rdm, redeemedBy: null, revokedAtMs: now }, now)).toBe(
        "revoked",
      );
    });

    it("filters tenants by trimmed search query and status while keeping trailing-space safety", () => {
      const users: AdminUserDto[] = [
        {
          id: "usr_admin",
          email: "admin@pilot.local",
          displayName: "Pilot Admin",
          role: "admin",
          status: "active",
          balanceNanoUsd: 42_800_000_000,
          activeKeysCount: 2,
          createdAtMs: 1,
          updatedAtMs: 1,
        },
        {
          id: "usr_alice",
          email: "alice@pilot.local",
          displayName: "Alice Chen",
          role: "user",
          status: "disabled",
          balanceNanoUsd: 0,
          activeKeysCount: 0,
          createdAtMs: 2,
          updatedAtMs: 2,
        },
      ];

      // Trailing space in rawQuery should still match after trim()
      expect(filterTenants(users, "alice ", "all").map((u) => u.id)).toEqual(["usr_alice"]);
      expect(filterTenants(users, "", "disabled").map((u) => u.id)).toEqual(["usr_alice"]);
      expect(filterTenants(users, "", "active").map((u) => u.id)).toEqual(["usr_admin"]);
    });

    it("paginates lists cleanly and hides pagination bar when <= pageSize", () => {
      const short = Array.from({ length: 20 }, (_, i) => i + 1);
      const pShort = paginateItems(short, 1, 20);
      expect(pShort.showPagination).toBe(false);
      expect(pShort.slice).toHaveLength(20);

      const long = Array.from({ length: 25 }, (_, i) => i + 1);
      const pPage2 = paginateItems(long, 2, 20);
      expect(pPage2.showPagination).toBe(true);
      expect(pPage2.totalPages).toBe(2);
      expect(pPage2.slice).toEqual([21, 22, 23, 24, 25]);
      // Clamps out-of-range page automatically
      expect(paginateItems(long, 99, 20).page).toBe(2);

      const pw = generateStrongPassword(16);
      expect(pw).toHaveLength(16);
      expect(/[A-Z]/.test(pw)).toBe(true);
      expect(/[a-z]/.test(pw)).toBe(true);
      expect(/[0-9]/.test(pw)).toBe(true);
    });
  });
});
