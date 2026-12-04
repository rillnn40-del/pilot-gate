/**
 * 钱包、兑换码与管理员租户治理 Mock 路由（Slice 2：wallet / admin/tenants / admin/codes）。
 */

import type {
  AdjustBalanceRequest,
  AdminTenantsResponse,
  AdminUserDto,
  CreateInvitesRequest,
  CreateRedemptionsRequest,
  InviteCodeDto,
  LedgerEntryDto,
  RedeemRequest,
  RedeemResponse,
  RedemptionCodeDto,
  ResetTenantPasswordRequest,
  UpdateUserStatusRequest,
  WalletBucketDto,
  WalletOverviewResponse,
} from "../types.ts";
import {
  type AuthenticatedContext,
  jsonResponse,
  type MockHttpResponse,
  type MockStore,
  parseJsonBody,
  safeDecodeSegment,
} from "./state.ts";

function toAdminUserDto(store: MockStore, u: MockStore["users"][number]): AdminUserDto {
  return {
    id: u.id,
    email: u.email,
    displayName: u.displayName,
    role: u.role,
    status: u.status,
    balanceNanoUsd: u.balanceNanoUsd,
    activeKeysCount: store.virtualKeys.filter((k) => k.userId === u.id && k.enabled).length,
    createdAtMs: u.createdAtMs,
    updatedAtMs: u.updatedAtMs,
  };
}

export function handleWalletAndTenantRoutes(
  store: MockStore,
  ctx: AuthenticatedContext,
): MockHttpResponse | null {
  const { method, subPath, body, user, scenario, now } = ctx;

  if (subPath === "/wallet/overview" && method === "GET") {
    const buckets: WalletBucketDto[] = Array.from({ length: 14 }, (_, idx) => {
      const dayOffset = 13 - idx;
      const bucketStartMs = now - dayOffset * 86_400_000;
      const d = new Date(bucketStartMs);
      const pad = (n: number) => String(n).padStart(2, "0");
      const isEmpty = scenario === "empty";
      return {
        bucketStartMs,
        label: `${pad(d.getMonth() + 1)}-${pad(d.getDate())}`,
        spendNanoUsd: isEmpty ? 0 : (idx * 310_000_000 + 180_000_000) % 2_400_000_000,
        requests: isEmpty ? 0 : 12 + ((idx * 17) % 64),
        failedRequests: isEmpty ? 0 : scenario === "degraded" && idx >= 11 ? 4 : idx === 9 ? 1 : 0,
      };
    });

    const userLedger =
      scenario === "empty"
        ? []
        : store.ledger
            .filter((item) => item.userId === user.id)
            .sort((a, b) => b.createdAtMs - a.createdAtMs)
            .map(({ userId: _uid, ...rest }) => rest);

    const totalRedeemed = userLedger
      .filter((item) => item.kind === "redeem")
      .reduce((acc, item) => acc + item.deltaNanoUsd, 0);

    const response: WalletOverviewResponse = {
      serverNowMs: now,
      balanceNanoUsd: scenario === "empty" ? 0 : user.balanceNanoUsd,
      totalRedeemedNanoUsd: scenario === "empty" ? 0 : totalRedeemed,
      spend24hNanoUsd: scenario === "empty" ? 0 : buckets[13]?.spendNanoUsd ?? 0,
      buckets,
      ledger: userLedger,
    };
    return jsonResponse(200, response);
  }

  if (subPath === "/wallet/redeem" && method === "POST") {
    const payload = parseJsonBody<RedeemRequest>(body);
    const codeStr = payload?.code?.trim() ?? "";
    if (!codeStr) {
      return store.errorResponse(400, "VALIDATION_FAILED", "请输入兑换码", {
        fields: { code: "兑换码不能为空" },
      });
    }

    const found = store.redemptionCodes.find(
      (rc) => rc.code === codeStr.toUpperCase() || rc.code === codeStr,
    );
    if (
      !found ||
      found.revokedAtMs !== null ||
      (found.expiresAtMs !== null && found.expiresAtMs <= now)
    ) {
      return store.errorResponse(400, "CODE_INVALID", "兑换码不存在、已过期或已作废", {
        fields: { code: "兑换码无效、已过期或已作废" },
      });
    }
    if (found.redeemedBy !== null) {
      return store.errorResponse(409, "CONFLICT_ALREADY_USED", "该兑换码已被核销");
    }

    found.redeemedBy = user.id;
    found.redeemedAtMs = now;
    user.balanceNanoUsd += found.amountNanoUsd;
    user.updatedAtMs = now;

    const entry: LedgerEntryDto = {
      id: store.nextId("led"),
      kind: "redeem",
      deltaNanoUsd: found.amountNanoUsd,
      balanceAfterNanoUsd: user.balanceNanoUsd,
      refId: found.code,
      note: `兑换码核销 (${found.batchTag || "手动发放"})`,
      createdAtMs: now,
    };
    store.ledger.unshift({ ...entry, userId: user.id });

    const res: RedeemResponse = {
      serverNowMs: now,
      redeemedNanoUsd: found.amountNanoUsd,
      balanceNanoUsd: user.balanceNanoUsd,
      ledgerItem: entry,
    };
    return jsonResponse(200, res);
  }

  if (subPath === "/admin/tenants" && method === "GET") {
    const rawLimit = Number.parseInt(ctx.urlObj.searchParams.get("limit") ?? "200", 10);
    const limit = Math.min(500, Math.max(1, Number.isFinite(rawLimit) ? rawLimit : 200));

    const sortedUsers = [...store.users]
      .sort((a, b) => b.createdAtMs - a.createdAtMs)
      .slice(0, limit)
      .map((u) => toAdminUserDto(store, u));
    const sortedInvites = [...store.inviteCodes]
      .sort((a, b) => b.createdAtMs - a.createdAtMs)
      .slice(0, limit);
    const sortedRedemptions = [...store.redemptionCodes]
      .sort((a, b) => b.createdAtMs - a.createdAtMs)
      .slice(0, limit);

    const unredeemedTotalNanoUsd = Number(
      store.redemptionCodes
        .filter(
          (c) =>
            c.redeemedBy === null &&
            c.revokedAtMs === null &&
            (c.expiresAtMs === null || c.expiresAtMs > now),
        )
        .reduce((acc, c) => acc + BigInt(Math.trunc(c.amountNanoUsd)), 0n),
    );

    const res: AdminTenantsResponse = {
      serverNowMs: now,
      users: sortedUsers,
      inviteCodes: sortedInvites,
      redemptionCodes: sortedRedemptions,
      summary: {
        totalUsers: store.users.length,
        activeUsers: store.users.filter((u) => u.status === "active").length,
        totalInvites: store.inviteCodes.length,
        unusedInvites: store.inviteCodes.filter(
          (c) =>
            c.usedBy === null &&
            c.revokedAtMs === null &&
            (c.expiresAtMs === null || c.expiresAtMs > now),
        ).length,
        totalRedemptions: store.redemptionCodes.length,
        unredeemedTotalNanoUsd,
      },
    };
    return jsonResponse(200, res);
  }

  const resetPwMatch = /^\/admin\/tenants\/users\/([^/]+)\/reset-password$/.exec(subPath);
  if (resetPwMatch && method === "POST") {
    const targetId = safeDecodeSegment(resetPwMatch[1] ?? "") ?? "";
    if (targetId === user.id) {
      return store.errorResponse(400, "VALIDATION_FAILED", "请使用左下角个人改密入口修改当前管理员密码");
    }
    const targetUser = store.users.find((u) => u.id === targetId);
    if (!targetUser) return store.errorResponse(404, "NOT_FOUND", "目标用户不存在");

    const payload = parseJsonBody<ResetTenantPasswordRequest>(body);
    const nextPassword = payload?.newPassword ?? "";
    if (nextPassword.length < 8 || nextPassword.length > 128) {
      return store.errorResponse(400, "VALIDATION_FAILED", "新密码长度需在 8 到 128 位之间", {
        fields: { newPassword: "密码长度需在 8 到 128 位之间" },
      });
    }
    const lowerNew = nextPassword.toLowerCase();
    if (
      lowerNew === "password" ||
      lowerNew === "12345678" ||
      lowerNew === "123456789" ||
      lowerNew === "admin123" ||
      lowerNew === "qwerty123"
    ) {
      return store.errorResponse(400, "VALIDATION_FAILED", "请勿使用过于简单的常见弱口令", {
        fields: { newPassword: "请勿使用常见弱口令" },
      });
    }

    targetUser.password = nextPassword;
    targetUser.updatedAtMs = now;
    for (const [tok, s] of store.sessions.entries()) {
      if (s.userId === targetUser.id) store.sessions.delete(tok);
    }
    return jsonResponse(200, { serverNowMs: now });
  }

  const adjustMatch = /^\/admin\/tenants\/users\/([^/]+)\/adjust-balance$/.exec(subPath);
  if (adjustMatch && method === "POST") {
    const targetUser = store.users.find((u) => u.id === adjustMatch[1]);
    if (!targetUser) return store.errorResponse(404, "NOT_FOUND", "目标用户不存在");

    const payload = parseJsonBody<AdjustBalanceRequest>(body);
    if (!payload || !Number.isFinite(payload.deltaNanoUsd) || payload.deltaNanoUsd === 0) {
      return store.errorResponse(400, "VALIDATION_FAILED", "调额数值必须是非零整数纳美元");
    }
    const delta = Math.trunc(payload.deltaNanoUsd);
    targetUser.balanceNanoUsd += delta;
    targetUser.updatedAtMs = now;
    store.ledger.unshift({
      id: store.nextId("led"),
      userId: targetUser.id,
      kind: "admin_adjust",
      deltaNanoUsd: delta,
      balanceAfterNanoUsd: targetUser.balanceNanoUsd,
      refId: user.id,
      note: payload.note?.trim() || "管理员手动调额",
      createdAtMs: now,
    });

    return jsonResponse(200, { serverNowMs: now, user: toAdminUserDto(store, targetUser) });
  }

  const statusMatch = /^\/admin\/tenants\/users\/([^/]+)\/status$/.exec(subPath);
  if (statusMatch && method === "PATCH") {
    const targetUser = store.users.find((u) => u.id === statusMatch[1]);
    if (!targetUser) return store.errorResponse(404, "NOT_FOUND", "目标用户不存在");
    if (targetUser.id === user.id) {
      return store.errorResponse(400, "VALIDATION_FAILED", "禁止停用当前登录的管理员自身账号");
    }
    const payload = parseJsonBody<UpdateUserStatusRequest>(body);
    if (!payload || (payload.status !== "active" && payload.status !== "disabled")) {
      return store.errorResponse(400, "VALIDATION_FAILED", "无效的账号状态");
    }
    targetUser.status = payload.status;
    targetUser.updatedAtMs = now;
    if (payload.status === "disabled") {
      for (const [tok, s] of store.sessions.entries()) {
        if (s.userId === targetUser.id) store.sessions.delete(tok);
      }
    }
    return jsonResponse(200, { serverNowMs: now, user: toAdminUserDto(store, targetUser) });
  }

  if (subPath === "/admin/codes/invites" && method === "POST") {
    const payload = parseJsonBody<CreateInvitesRequest>(body);
    const count = payload?.count ?? 0;
    if (!Number.isInteger(count) || count < 1 || count > 50) {
      return store.errorResponse(400, "VALIDATION_FAILED", "单次生成数量必须在 1 到 50 之间");
    }
    const expiresAtMs =
      payload?.expiresInDays && payload.expiresInDays > 0
        ? now + payload.expiresInDays * 86_400_000
        : null;
    const created: InviteCodeDto[] = Array.from({ length: count }, () => {
      const item: InviteCodeDto = {
        code: `PILOT-INV-${store.nextId("").replace("_", "").toUpperCase()}`,
        note: payload?.note?.trim() ?? "",
        createdBy: user.id,
        usedBy: null,
        usedAtMs: null,
        revokedAtMs: null,
        expiresAtMs,
        createdAtMs: now,
      };
      store.inviteCodes.unshift(item);
      return item;
    });
    return jsonResponse(201, { serverNowMs: now, codes: created });
  }

  if (subPath === "/admin/codes/redemptions" && method === "POST") {
    const payload = parseJsonBody<CreateRedemptionsRequest>(body);
    const count = payload?.count ?? 0;
    const amount = payload?.amountNanoUsd ?? 0;
    if (!Number.isInteger(count) || count < 1 || count > 50 || !Number.isFinite(amount) || amount <= 0) {
      return store.errorResponse(400, "VALIDATION_FAILED", "生成数量需在 1..50 之间且面额必须大于 0");
    }
    const expiresAtMs =
      payload?.expiresInDays && payload.expiresInDays > 0
        ? now + payload.expiresInDays * 86_400_000
        : null;
    const created: RedemptionCodeDto[] = Array.from({ length: count }, () => {
      const item: RedemptionCodeDto = {
        code: `PILOT-GIFT-${store.nextId("").replace("_", "").toUpperCase()}`,
        amountNanoUsd: Math.trunc(amount),
        batchTag: payload?.batchTag?.trim() ?? "",
        createdBy: user.id,
        redeemedBy: null,
        redeemedAtMs: null,
        revokedAtMs: null,
        expiresAtMs,
        createdAtMs: now,
      };
      store.redemptionCodes.unshift(item);
      return item;
    });
    return jsonResponse(201, { serverNowMs: now, codes: created });
  }

  const revokeInviteMatch = /^\/admin\/codes\/invites\/([^/]+)\/revoke$/.exec(subPath);
  if (revokeInviteMatch && method === "POST") {
    const rawCode = safeDecodeSegment(revokeInviteMatch[1] ?? "");
    const normalized = rawCode?.trim().toUpperCase() ?? "";
    const found = store.inviteCodes.find((c) => c.code.toUpperCase() === normalized);
    if (!found) return store.errorResponse(404, "NOT_FOUND", "邀请码不存在");
    if (found.usedBy !== null) {
      return store.errorResponse(409, "CONFLICT_ALREADY_USED", "已核销的邀请码不可作废");
    }
    if (found.revokedAtMs === null) {
      found.revokedAtMs = now;
    }
    return jsonResponse(200, { serverNowMs: now, code: found });
  }

  const revokeRedemptionMatch = /^\/admin\/codes\/redemptions\/([^/]+)\/revoke$/.exec(subPath);
  if (revokeRedemptionMatch && method === "POST") {
    const rawCode = safeDecodeSegment(revokeRedemptionMatch[1] ?? "");
    const normalized = rawCode?.trim().toUpperCase() ?? "";
    const found = store.redemptionCodes.find((c) => c.code.toUpperCase() === normalized);
    if (!found) return store.errorResponse(404, "NOT_FOUND", "兑换码不存在");
    if (found.redeemedBy !== null) {
      return store.errorResponse(409, "CONFLICT_ALREADY_USED", "已核销的兑换码不可作废");
    }
    if (found.revokedAtMs === null) {
      found.revokedAtMs = now;
    }
    return jsonResponse(200, { serverNowMs: now, code: found });
  }

  return null;
}
