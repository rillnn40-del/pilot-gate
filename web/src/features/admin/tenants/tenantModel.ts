import { parseUsdToNano } from "../../../shared/format";
import type {
  AdminUserDto,
  InviteCodeDto,
  RedemptionCodeDto,
  UserStatus,
} from "@/shared/types";

export type VoucherKind = "redemption" | "invite";
export type VoucherStatusFilter = "all" | "unused" | "used";
export type VoucherLifecycleState = "unused" | "used" | "expired";
export type TenantStatusFilter = "all" | UserStatus;

export type ParsedUsdAdjustment =
  | {
      ok: true;
      deltaNanoUsd: number;
      projectedBalanceNanoUsd: number;
    }
  | {
      ok: false;
      reason: string;
    };

const MIN_SAFE_BIG = BigInt(Number.MIN_SAFE_INTEGER);
const MAX_SAFE_BIG = BigInt(Number.MAX_SAFE_INTEGER);

/**
 * 解析管理员手动正负 USD 调额草稿（纯字符串定点解析 + BigInt 加减，零 IEEE-754 浮点误差）。
 */
export function parseSignedUsdAdjustment(
  draft: string,
  currentBalanceNanoUsd: number,
): ParsedUsdAdjustment {
  const trimmed = draft.trim();
  if (trimmed.length === 0) {
    return { ok: false, reason: "请输入正负 USD 调额金额（如 +10.00 或 -2.50）" };
  }

  const deltaNanoUsd = parseUsdToNano(trimmed);
  if (deltaNanoUsd === null) {
    return { ok: false, reason: "请输入合法的数字金额（最多 9 位小数，不含货币符号）" };
  }

  if (deltaNanoUsd === 0) {
    return { ok: false, reason: "调额变动不能为 0" };
  }

  const baseBig = BigInt(
    Number.isFinite(currentBalanceNanoUsd) ? Math.trunc(currentBalanceNanoUsd) : 0,
  );
  const projectedBig = baseBig + BigInt(deltaNanoUsd);
  if (projectedBig < MIN_SAFE_BIG || projectedBig > MAX_SAFE_BIG) {
    return { ok: false, reason: "调额后余额超出安全整数范围" };
  }

  return {
    ok: true,
    deltaNanoUsd,
    projectedBalanceNanoUsd: Number(projectedBig),
  };
}

/**
 * 解析兑换码单张正数 USD 面额草稿。
 */
export function parsePositiveUsdFaceValue(draft: string):
  | { ok: true; amountNanoUsd: number }
  | { ok: false; reason: string } {
  const trimmed = draft.trim();
  if (trimmed.length === 0) {
    return { ok: false, reason: "请输入单张兑换码 USD 面额" };
  }
  const amountNanoUsd = parseUsdToNano(trimmed);
  if (amountNanoUsd === null || amountNanoUsd <= 0) {
    return { ok: false, reason: "兑换码单张面额必须大于 $0.00" };
  }
  return { ok: true, amountNanoUsd };
}

/**
 * 用纯 BigInt 计算本批次兑换码总面额（count * amountNanoUsd）。
 */
export function computeBatchTotalNanoUsd(count: number, amountNanoUsd: number): number | null {
  if (!Number.isInteger(count) || count <= 0 || !Number.isFinite(amountNanoUsd) || amountNanoUsd <= 0) {
    return null;
  }
  const prod = BigInt(count) * BigInt(Math.trunc(amountNanoUsd));
  if (prod > MAX_SAFE_BIG) return null;
  return Number(prod);
}

/**
 * 解析可选有效天数（空串代表永不过期，非空需为 1..3650 整数）。
 */
export function parseOptionalExpiresInDays(draft: string):
  | { ok: true; expiresInDays: number | undefined }
  | { ok: false; reason: string } {
  const trimmed = draft.trim();
  if (trimmed.length === 0) {
    return { ok: true, expiresInDays: undefined };
  }
  if (!/^\d+$/.test(trimmed)) {
    return { ok: false, reason: "有效天数需为 1–3650 的正整数，留空表示永不过期" };
  }
  const days = Number.parseInt(trimmed, 10);
  if (!Number.isInteger(days) || days < 1 || days > 3650) {
    return { ok: false, reason: "有效天数需在 1 到 3650 天之间" };
  }
  return { ok: true, expiresInDays: days };
}

/**
 * 将新签发的券码集合格式化为按行分隔的剪贴板纯文本。
 */
export function formatBatchCodesClipboardText(
  codes: ReadonlyArray<{ code: string }>,
): string {
  return codes
    .map((item) => item.code.trim())
    .filter((code) => code.length > 0)
    .join("\n");
}

export function resolveInviteLifecycle(
  item: InviteCodeDto,
  calibratedNowMs: number,
): VoucherLifecycleState {
  if (item.usedBy !== null) {
    return "used";
  }
  if (item.expiresAtMs !== null && item.expiresAtMs <= calibratedNowMs) {
    return "expired";
  }
  return "unused";
}

export function resolveRedemptionLifecycle(
  item: RedemptionCodeDto,
  calibratedNowMs: number,
): VoucherLifecycleState {
  if (item.redeemedBy !== null) {
    return "used";
  }
  if (item.expiresAtMs !== null && item.expiresAtMs <= calibratedNowMs) {
    return "expired";
  }
  return "unused";
}

export function matchesVoucherStatusFilter(
  state: VoucherLifecycleState,
  filter: VoucherStatusFilter,
): boolean {
  if (filter === "all") return true;
  if (filter === "used") return state === "used";
  // "unused" 标签展示尚未被核销的券码（含可用及已过期未核销），便于管理员统一盘点未消费库存
  return state !== "used";
}

/**
 * 按搜索词（下游 trim，保留输入框尾随空格安全）与账号状态过滤租户列表。
 */
export function filterTenants(
  users: readonly AdminUserDto[],
  rawQuery: string,
  statusFilter: TenantStatusFilter,
): AdminUserDto[] {
  const needle = rawQuery.trim().toLowerCase();
  return users.filter((user) => {
    if (statusFilter !== "all" && user.status !== statusFilter) {
      return false;
    }
    if (!needle) {
      return true;
    }
    return (
      user.email.toLowerCase().includes(needle) ||
      user.displayName.toLowerCase().includes(needle) ||
      user.id.toLowerCase().includes(needle)
    );
  });
}
