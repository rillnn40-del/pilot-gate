import { formatInteger, formatNanoUsd, formatPercent, parseUsdToNano } from "../../shared/format";
import type { UpdateKeyRequest, VirtualKeyDto } from "../../shared/types";

export const EXPIRING_SOON_WINDOW_MS = 3 * 86_400_000;
export const DEFAULT_QUOTA_LIMIT_USD = 10;

export type QuotaHealthLevel = "unlimited" | "ok" | "warn" | "critical" | "exhausted";

export interface KeyQuotaUsage {
  hasLimit: boolean;
  /** 0..100 的已用配额百分比；无上限或异常值严格返回 null，绝不产生 NaN。 */
  usedPercent: number | null;
  /** 格式化后的百分比文案：有上限如 "14.4%"，无上限显 "—" */
  usedPercentLabel: string;
  /** BigInt 定点计算出的剩余纳美元（非负钳制）；无上限返回 null */
  remainingNanoUsd: number | null;
  level: QuotaHealthLevel;
  /** 传给 SunsetPixelMeter 的阈值参数（正常时 null 保持墨色，高水位整条切琥珀或绯红） */
  meterWarnAt: number | null;
  meterLowAt: number | null;
}

export type KeyExpirationKind = "never" | "valid" | "expiring_soon" | "expired";

export interface KeyExpirationState {
  state: KeyExpirationKind;
  isExpired: boolean;
  isExpiringSoon: boolean;
  remainingMs: number | null;
  label: string;
}

export type KeyPrimaryStatusKind = "active" | "warning" | "exhausted" | "expired" | "disabled";

export interface KeyPrimaryStatus {
  status: KeyPrimaryStatusKind;
  label: string;
  badgeVariant: "ok" | "warn" | "err" | "neutral";
}

export type KeyStatusFilter = "all" | "active" | "disabled" | "expired";

export interface KeyFilterCriteria {
  query: string;
  status: KeyStatusFilter;
}

export interface KeyStatusCounts {
  all: number;
  active: number;
  disabled: number;
  expired: number;
}

export type KeysEmptyKind = "none" | "empty" | "filtered-empty";

export interface FilteredKeysResult {
  items: VirtualKeyDto[];
  emptyKind: KeysEmptyKind;
}

export type KeyEditableField =
  | "name"
  | "enabled"
  | "rpmLimit"
  | "quotaLimit"
  | "allowedModels"
  | "expiresAt";

export interface KeyEditDraft {
  name: string;
  enabled: boolean;
  rpmLimit: number;
  hasQuotaLimit: boolean;
  quotaLimitUsd: number;
  allowedModels: string[];
  expiresAtInput: string;
}

export interface KeyDirtySummary {
  isDirty: boolean;
  dirtyCount: number;
  dirtyFields: ReadonlySet<KeyEditableField>;
}

export interface KeyConflictDiffItem {
  field: KeyEditableField;
  label: string;
  draftValue: string;
  serverValue: string;
  changedOnServer: boolean;
}

export interface KeyConflictSummary {
  baseVersion: number;
  latestVersion: number;
  items: KeyConflictDiffItem[];
}

function isFiniteNonNegative(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0;
}

/**
 * 将美元数值通过 6 位定点字符串解析为精确整数纳美元，彻底杜绝 19.99 * 1e9 浮点漂移。
 */
export function usdNumberToNano(usd: number): number {
  if (!Number.isFinite(usd) || usd < 0) return 0;
  const clamped = Math.min(1_000_000, Math.max(0, usd));
  const fixed = clamped.toFixed(6);
  return parseUsdToNano(fixed) ?? 0;
}

/**
 * 将纳美元安全转为供 NumericDraftInput 展示的美元数值（保留最多 6 位有效小数）。
 */
export function nanoToUsdNumber(nanoUsd: number | null | undefined): number {
  if (!isFiniteNonNegative(nanoUsd)) return DEFAULT_QUOTA_LIMIT_USD;
  const formatted = formatNanoUsd(nanoUsd, {
    currencySymbol: "",
    minimumFractionDigits: 0,
    maximumFractionDigits: 6,
  }).replace(/,/g, "");
  const parsed = Number(formatted);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : DEFAULT_QUOTA_LIMIT_USD;
}

/**
 * 配额使用率纯计算：
 * - 无上限（null/undefined/非有限/负数）一律返回 usedPercent: null 与 "—"，绝不产生 NaN；
 * - 零上限（0）单独守卫除零，返回 100% exhausted；
 * - 剩余额度采用 BigInt 精确减法。
 */
export function computeKeyQuotaUsage(
  quotaUsedNanoUsd: number | null | undefined,
  quotaLimitNanoUsd: number | null | undefined,
): KeyQuotaUsage {
  if (!isFiniteNonNegative(quotaLimitNanoUsd)) {
    return {
      hasLimit: false,
      usedPercent: null,
      usedPercentLabel: "—",
      remainingNanoUsd: null,
      level: "unlimited",
      meterWarnAt: null,
      meterLowAt: null,
    };
  }

  const limitBig = BigInt(Math.trunc(quotaLimitNanoUsd));
  const safeUsed = isFiniteNonNegative(quotaUsedNanoUsd) ? Math.trunc(quotaUsedNanoUsd) : 0;
  const usedBig = BigInt(safeUsed);

  if (limitBig === 0n) {
    return {
      hasLimit: true,
      usedPercent: 100,
      usedPercentLabel: formatPercent(100, 1),
      remainingNanoUsd: 0,
      level: "exhausted",
      meterWarnAt: null,
      meterLowAt: 100,
    };
  }

  const remBig = limitBig > usedBig ? limitBig - usedBig : 0n;
  const remainingNanoUsd = Number(remBig);

  if (usedBig >= limitBig) {
    return {
      hasLimit: true,
      usedPercent: 100,
      usedPercentLabel: formatPercent(100, 1),
      remainingNanoUsd: 0,
      level: "exhausted",
      meterWarnAt: null,
      meterLowAt: 100,
    };
  }

  if (usedBig === 0n) {
    return {
      hasLimit: true,
      usedPercent: 0,
      usedPercentLabel: formatPercent(0, 1),
      remainingNanoUsd,
      level: "ok",
      meterWarnAt: null,
      meterLowAt: null,
    };
  }

  // 万分比 BigInt 算术换算百分比，正数消耗至少给 0.1% 以保证 PixelMeter 点亮 >= 1 格
  const basisPoints = Number((usedBig * 10_000n) / limitBig);
  const usedPercent = basisPoints === 0 ? 0.1 : Math.min(100, basisPoints / 100);

  if (usedPercent >= 95) {
    return {
      hasLimit: true,
      usedPercent,
      usedPercentLabel: formatPercent(usedPercent, 1),
      remainingNanoUsd,
      level: "critical",
      meterWarnAt: null,
      meterLowAt: 100,
    };
  }

  if (usedPercent >= 80) {
    return {
      hasLimit: true,
      usedPercent,
      usedPercentLabel: formatPercent(usedPercent, 1),
      remainingNanoUsd,
      level: "warn",
      meterWarnAt: 100,
      meterLowAt: null,
    };
  }

  return {
    hasLimit: true,
    usedPercent,
    usedPercentLabel: formatPercent(usedPercent, 1),
    remainingNanoUsd,
    level: "ok",
    meterWarnAt: null,
    meterLowAt: null,
  };
}

export function resolveKeyExpirationState(
  expiresAtMs: number | null | undefined,
  nowMs: number,
): KeyExpirationState {
  if (expiresAtMs === null || expiresAtMs === undefined || !Number.isFinite(expiresAtMs)) {
    return {
      state: "never",
      isExpired: false,
      isExpiringSoon: false,
      remainingMs: null,
      label: "永不过期",
    };
  }

  const safeNow = Number.isFinite(nowMs) ? nowMs : Date.now();
  const diffMs = expiresAtMs - safeNow;

  if (diffMs <= 0) {
    return {
      state: "expired",
      isExpired: true,
      isExpiringSoon: false,
      remainingMs: 0,
      label: "已过期",
    };
  }

  if (diffMs <= EXPIRING_SOON_WINDOW_MS) {
    let label: string;
    if (diffMs < 3_600_000) {
      label = `${Math.max(1, Math.ceil(diffMs / 60_000))} 分钟后过期`;
    } else if (diffMs < 86_400_000) {
      label = `${Math.ceil(diffMs / 3_600_000)} 小时后过期`;
    } else {
      label = `${Math.ceil(diffMs / 86_400_000)} 天后过期`;
    }
    return {
      state: "expiring_soon",
      isExpired: false,
      isExpiringSoon: true,
      remainingMs: diffMs,
      label,
    };
  }

  const days = Math.floor(diffMs / 86_400_000);
  return {
    state: "valid",
    isExpired: false,
    isExpiringSoon: false,
    remainingMs: diffMs,
    label: `剩余 ${days} 天`,
  };
}

export function resolveKeyPrimaryStatus(
  key: Pick<VirtualKeyDto, "enabled" | "expiresAtMs" | "quotaLimitNanoUsd" | "quotaUsedNanoUsd">,
  nowMs: number,
): KeyPrimaryStatus {
  if (!key.enabled) {
    return { status: "disabled", label: "已停用", badgeVariant: "neutral" };
  }

  const exp = resolveKeyExpirationState(key.expiresAtMs, nowMs);
  if (exp.isExpired) {
    return { status: "expired", label: "已过期", badgeVariant: "err" };
  }

  const quota = computeKeyQuotaUsage(key.quotaUsedNanoUsd, key.quotaLimitNanoUsd);
  if (quota.level === "exhausted") {
    return { status: "exhausted", label: "配额耗尽", badgeVariant: "err" };
  }

  if (exp.isExpiringSoon) {
    return { status: "warning", label: "即将过期", badgeVariant: "warn" };
  }

  if (quota.level === "warn" || quota.level === "critical") {
    return { status: "warning", label: "配额预警", badgeVariant: "warn" };
  }

  return { status: "active", label: "启用中", badgeVariant: "ok" };
}

export function countKeysByStatus(keys: readonly VirtualKeyDto[], nowMs: number): KeyStatusCounts {
  let active = 0;
  let disabled = 0;
  let expired = 0;

  for (const key of keys) {
    const isExp = resolveKeyExpirationState(key.expiresAtMs, nowMs).isExpired;
    if (isExp) expired += 1;
    if (!key.enabled) {
      disabled += 1;
    } else if (!isExp) {
      active += 1;
    }
  }

  return {
    all: keys.length,
    active,
    disabled,
    expired,
  };
}

export function filterVirtualKeys(
  keys: readonly VirtualKeyDto[],
  criteria: KeyFilterCriteria,
  nowMs: number,
): FilteredKeysResult {
  if (keys.length === 0) {
    return { items: [], emptyKind: "empty" };
  }

  const needle = criteria.query.trim().toLowerCase();

  const items = keys.filter((key) => {
    const isExp = resolveKeyExpirationState(key.expiresAtMs, nowMs).isExpired;
    if (criteria.status === "active" && (!key.enabled || isExp)) return false;
    if (criteria.status === "disabled" && key.enabled) return false;
    if (criteria.status === "expired" && !isExp) return false;

    if (!needle) return true;
    if (key.name.toLowerCase().includes(needle)) return true;
    if (key.keyMask.toLowerCase().includes(needle)) return true;
    return key.allowedModels.some((m) => m.toLowerCase().includes(needle));
  });

  return {
    items,
    emptyKind: items.length === 0 ? "filtered-empty" : "none",
  };
}

export function msToDatetimeLocal(epochMs: number | null | undefined): string {
  if (epochMs === null || epochMs === undefined || !Number.isFinite(epochMs) || epochMs <= 0) {
    return "";
  }
  const d = new Date(epochMs);
  if (Number.isNaN(d.getTime())) return "";
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function datetimeLocalToMs(value: string): number | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const ts = new Date(trimmed).getTime();
  return Number.isFinite(ts) && ts > 0 ? ts : null;
}

export function normalizeModelList(models: readonly string[]): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of models) {
    const clean = raw.trim();
    if (clean && !seen.has(clean)) {
      seen.add(clean);
      out.push(clean);
    }
  }
  return out;
}

function sameModelSet(a: readonly string[], b: readonly string[]): boolean {
  const normA = normalizeModelList(a).sort();
  const normB = normalizeModelList(b).sort();
  if (normA.length !== normB.length) return false;
  for (let i = 0; i < normA.length; i += 1) {
    if (normA[i] !== normB[i]) return false;
  }
  return true;
}

export function toKeyEditDraft(key: VirtualKeyDto): KeyEditDraft {
  const hasQuotaLimit = key.quotaLimitNanoUsd !== null && Number.isFinite(key.quotaLimitNanoUsd);
  return {
    name: key.name,
    enabled: key.enabled,
    rpmLimit: key.rpmLimit,
    hasQuotaLimit,
    quotaLimitUsd: hasQuotaLimit ? nanoToUsdNumber(key.quotaLimitNanoUsd) : DEFAULT_QUOTA_LIMIT_USD,
    allowedModels: normalizeModelList(key.allowedModels),
    expiresAtInput: msToDatetimeLocal(key.expiresAtMs),
  };
}

export function diffKeyEditDraft(draft: KeyEditDraft, baselineKey: VirtualKeyDto): KeyDirtySummary {
  const base = toKeyEditDraft(baselineKey);
  const dirty = new Set<KeyEditableField>();

  if (draft.name.trim() !== base.name.trim()) {
    dirty.add("name");
  }
  if (draft.enabled !== base.enabled) {
    dirty.add("enabled");
  }
  if (Math.round(draft.rpmLimit) !== Math.round(base.rpmLimit)) {
    dirty.add("rpmLimit");
  }
  if (
    draft.hasQuotaLimit !== base.hasQuotaLimit ||
    (draft.hasQuotaLimit && usdNumberToNano(draft.quotaLimitUsd) !== usdNumberToNano(base.quotaLimitUsd))
  ) {
    dirty.add("quotaLimit");
  }
  if (!sameModelSet(draft.allowedModels, base.allowedModels)) {
    dirty.add("allowedModels");
  }
  if (draft.expiresAtInput.trim() !== base.expiresAtInput.trim()) {
    dirty.add("expiresAt");
  }

  return {
    isDirty: dirty.size > 0,
    dirtyCount: dirty.size,
    dirtyFields: dirty,
  };
}

export function toUpdateKeyPayload(
  draft: KeyEditDraft,
  baselineKey: VirtualKeyDto,
  expectedVersion: number,
): UpdateKeyRequest {
  const diff = diffKeyEditDraft(draft, baselineKey);
  const trimmedName = draft.name.trim() || baselineKey.name;
  const clampedRpm = Math.min(10_000, Math.max(1, Math.round(draft.rpmLimit)));

  const quotaLimitNanoUsd = !draft.hasQuotaLimit
    ? null
    : diff.dirtyFields.has("quotaLimit")
      ? usdNumberToNano(draft.quotaLimitUsd)
      : baselineKey.quotaLimitNanoUsd;

  const expiresAtMs = diff.dirtyFields.has("expiresAt")
    ? datetimeLocalToMs(draft.expiresAtInput)
    : baselineKey.expiresAtMs;

  return {
    expectedVersion,
    name: trimmedName,
    enabled: draft.enabled,
    rpmLimit: clampedRpm,
    quotaLimitNanoUsd,
    allowedModels: normalizeModelList(draft.allowedModels),
    expiresAtMs,
  };
}

function formatModelsSummary(models: readonly string[]): string {
  const clean = normalizeModelList(models);
  return clean.length === 0 ? "全部已启用模型" : clean.join(", ");
}

function formatQuotaSummary(nanoUsd: number | null): string {
  return nanoUsd === null ? "无上限 / —" : formatNanoUsd(nanoUsd);
}

function formatExpirySummary(expiresAtInput: string): string {
  const trimmed = expiresAtInput.trim();
  return trimmed ? trimmed.replace("T", " ") : "永不过期";
}

/**
 * 计算 412 CONFLICT_STALE_VERSION 页内冲突对比摘要：
 * 展示服务端最新值与本地草稿在发生变化或存在分歧字段上的对照清单。
 */
export function summarizeKeyConflictDiff(
  draft: KeyEditDraft,
  baseKey: VirtualKeyDto,
  latestServerKey: VirtualKeyDto,
): KeyConflictSummary {
  const latestDraftView = toKeyEditDraft(latestServerKey);
  const baseDraftView = toKeyEditDraft(baseKey);
  const items: KeyConflictDiffItem[] = [];

  const pushIfRelevant = (
    field: KeyEditableField,
    label: string,
    draftValue: string,
    serverValue: string,
    changedOnServer: boolean,
  ) => {
    if (changedOnServer || draftValue !== serverValue) {
      items.push({ field, label, draftValue, serverValue, changedOnServer });
    }
  };

  pushIfRelevant(
    "name",
    "名称",
    draft.name.trim() || "—",
    latestServerKey.name,
    baseKey.name !== latestServerKey.name,
  );

  pushIfRelevant(
    "enabled",
    "状态",
    draft.enabled ? "启用中" : "已停用",
    latestServerKey.enabled ? "启用中" : "已停用",
    baseKey.enabled !== latestServerKey.enabled,
  );

  pushIfRelevant(
    "rpmLimit",
    "RPM 上限",
    `${formatInteger(draft.rpmLimit)} RPM`,
    `${formatInteger(latestServerKey.rpmLimit)} RPM`,
    baseKey.rpmLimit !== latestServerKey.rpmLimit,
  );

  const draftQuotaNano = draft.hasQuotaLimit ? usdNumberToNano(draft.quotaLimitUsd) : null;
  pushIfRelevant(
    "quotaLimit",
    "配额上限",
    formatQuotaSummary(draftQuotaNano),
    formatQuotaSummary(latestServerKey.quotaLimitNanoUsd),
    baseKey.quotaLimitNanoUsd !== latestServerKey.quotaLimitNanoUsd,
  );

  pushIfRelevant(
    "allowedModels",
    "模型白名单",
    formatModelsSummary(draft.allowedModels),
    formatModelsSummary(latestServerKey.allowedModels),
    !sameModelSet(baseKey.allowedModels, latestServerKey.allowedModels),
  );

  pushIfRelevant(
    "expiresAt",
    "过期时间",
    formatExpirySummary(draft.expiresAtInput),
    formatExpirySummary(latestDraftView.expiresAtInput),
    baseDraftView.expiresAtInput !== latestDraftView.expiresAtInput,
  );

  return {
    baseVersion: baseKey.version,
    latestVersion: latestServerKey.version,
    items,
  };
}
