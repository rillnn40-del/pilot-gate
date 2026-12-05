/**
 * 领域纯格式化、定点纳美元算术、服务端时钟偏移校准与剪贴板降级工具。
 * 严格遵守 AGENTS.md 硬不变量 #1（禁浮点计算金额）与 L2 console-ui-craft 硬契约（缺失显 '—' 禁 NaN、相对时间校表钳制）。
 */

export const NANO_PER_USD = 1_000_000_000;
const NANO_SCALE_BIG = 1_000_000_000n;
const ONE_MILLION_BIG = 1_000_000n;

export interface FormatNanoUsdOptions {
  minimumFractionDigits?: number;
  maximumFractionDigits?: number;
  currencySymbol?: string;
  signed?: boolean;
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

/**
 * 使用纯 BigInt 定点整数算术将纳美元格式化为可读金额；缺失或非有限值一律返回 "—"。
 */
export function formatNanoUsd(
  nanoUsd: number | null | undefined,
  options?: FormatNanoUsdOptions,
): string {
  if (!isFiniteNumber(nanoUsd)) return "—";

  const minFrac = Math.min(9, Math.max(0, Math.trunc(options?.minimumFractionDigits ?? 2)));
  const maxFrac = Math.min(9, Math.max(minFrac, Math.trunc(options?.maximumFractionDigits ?? 2)));
  const symbol = options?.currencySymbol ?? "$";

  const raw = BigInt(Math.trunc(nanoUsd));
  const absNano = raw < 0n ? -raw : raw;
  const dropDigits = 9 - maxFrac;
  const divisor = 10n ** BigInt(dropDigits);
  const rounded = dropDigits === 0 ? absNano : (absNano + divisor / 2n) / divisor;

  const outScale = 10n ** BigInt(maxFrac);
  const intPart = rounded / outScale;
  let fracStr = maxFrac === 0 ? "" : (rounded % outScale).toString().padStart(maxFrac, "0");

  while (fracStr.length > minFrac && fracStr.endsWith("0")) {
    fracStr = fracStr.slice(0, -1);
  }

  const formattedInt = intPart.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  const sign =
    rounded > 0n && raw < 0n ? "-" : options?.signed && rounded > 0n && raw > 0n ? "+" : "";
  return `${sign}${symbol}${formattedInt}${fracStr.length > 0 ? `.${fracStr}` : ""}`;
}

/**
 * 纯字符串定点解析美元输入为纳美元整数，杜绝 19.99 * 1e9 的 IEEE-754 精度漂移。
 */
export function parseUsdToNano(input: string): number | null {
  const trimmed = input.trim();
  const match = /^([+-])?(\d+)(?:\.(\d{1,9}))?$/.exec(trimmed);
  if (!match) return null;

  const sign = match[1] === "-" ? -1n : 1n;
  const wholePart = BigInt(match[2] ?? "0") * NANO_SCALE_BIG;
  const fracPart = BigInt((match[3] ?? "").padEnd(9, "0"));
  const total = sign * (wholePart + fracPart);

  if (total < BigInt(Number.MIN_SAFE_INTEGER) || total > BigInt(Number.MAX_SAFE_INTEGER)) {
    return null;
  }
  return Number(total);
}

/**
 * 按硬不变量 #1 计算单次消耗：ceil(tokens * priceNanoPer1m / 1_000_000)。
 * 付费模型只要产生正数 token 至少扣 1 nano-USD。
 */
export function ceilTokenCostNanoUsd(tokens: number, priceNanoPer1m: number): bigint {
  if (!isFiniteNumber(tokens) || !isFiniteNumber(priceNanoPer1m)) return 0n;
  const t = BigInt(Math.max(0, Math.trunc(tokens)));
  const p = BigInt(Math.max(0, Math.trunc(priceNanoPer1m)));
  if (t === 0n || p === 0n) return 0n;
  const prod = t * p;
  return (prod + ONE_MILLION_BIG - 1n) / ONE_MILLION_BIG;
}

export function formatInteger(value: number | null | undefined): string {
  if (!isFiniteNumber(value)) return "—";
  return Math.round(value).toLocaleString("en-US");
}

export function formatPercent(value: number | null | undefined, decimals = 1): string {
  if (!isFiniteNumber(value)) return "—";
  const safeDecimals = Math.min(4, Math.max(0, Math.trunc(decimals)));
  return `${value.toFixed(safeDecimals)}%`;
}

export function formatLatencyMs(ms: number | null | undefined): string {
  if (!isFiniteNumber(ms) || ms < 0) return "—";
  if (ms < 10_000) return `${Math.round(ms)}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
}

export function formatTimestamp(epochMs: number | null | undefined, referenceNowMs?: number): string {
  if (!isFiniteNumber(epochMs) || epochMs <= 0) return "—";
  const date = new Date(epochMs);
  if (Number.isNaN(date.getTime())) return "—";

  const pad = (n: number) => String(n).padStart(2, "0");
  const hms = `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;

  const nowDate = new Date(isFiniteNumber(referenceNowMs) ? referenceNowMs : getCalibratedNowMs());
  const sameDay =
    date.getFullYear() === nowDate.getFullYear() &&
    date.getMonth() === nowDate.getMonth() &&
    date.getDate() === nowDate.getDate();

  if (sameDay) return hms;
  return `${pad(date.getMonth() + 1)}/${pad(date.getDate())} ${hms}`;
}

/* ---------- 服务端时钟偏移校准（serverNowMs - clientNowMs） ---------- */

let calibratedOffsetMs = 0;

export function recordServerTime(
  serverNowMs: number | null | undefined,
  clientNowMs: number = Date.now(),
): number {
  if (isFiniteNumber(serverNowMs) && isFiniteNumber(clientNowMs)) {
    calibratedOffsetMs = Math.trunc(serverNowMs - clientNowMs);
  }
  return calibratedOffsetMs;
}

export const recordServerNowMs = recordServerTime;

export function getClockOffsetMs(): number {
  return calibratedOffsetMs;
}

export function resetClockOffset(): void {
  calibratedOffsetMs = 0;
}

export function getCalibratedNowMs(
  clientNowMs: number = Date.now(),
  offsetMs: number = calibratedOffsetMs,
): number {
  const safeClient = isFiniteNumber(clientNowMs) ? clientNowMs : Date.now();
  const safeOffset = isFiniteNumber(offsetMs) ? offsetMs : 0;
  return safeClient + safeOffset;
}

/**
 * 相对时间格式化：叠加服务端时钟偏移并用 Math.max(0, ...) 钳制单调非负，杜绝 "-4s ago"。
 */
export function formatRelativeAge(
  eventMs: number | null | undefined,
  clientNowMs: number = Date.now(),
  clockOffsetMs: number = calibratedOffsetMs,
): string {
  if (!isFiniteNumber(eventMs)) return "—";
  const nowCalibrated = getCalibratedNowMs(clientNowMs, clockOffsetMs);
  const elapsedSec = Math.floor(Math.max(0, nowCalibrated - eventMs) / 1000);
  if (elapsedSec < 45) return "刚刚";
  if (elapsedSec < 3600) return `${Math.floor(elapsedSec / 60)} 分钟前`;
  if (elapsedSec < 86400) return `${Math.floor(elapsedSec / 3600)} 小时前`;
  return `${Math.floor(elapsedSec / 86400)} 天前`;
}

/* ---------- 非 HTTPS 安全剪贴板降级 ---------- */

interface ClipboardLike {
  writeText: (text: string) => Promise<void>;
}

export interface CopyTextEnv {
  clipboard?: ClipboardLike | undefined;
  doc?: Document | undefined;
}

export async function copyText(text: string, env?: CopyTextEnv): Promise<boolean> {
  const clipboard =
    env && "clipboard" in env
      ? env.clipboard
      : typeof navigator !== "undefined"
        ? navigator.clipboard
        : undefined;

  if (clipboard && typeof clipboard.writeText === "function") {
    try {
      await clipboard.writeText(text);
      return true;
    } catch {
      /* fall through to legacy textarea copy */
    }
  }

  const doc = env?.doc ?? (typeof document !== "undefined" ? document : undefined);
  if (!doc || !doc.body) return false;

  const activeEl = doc.activeElement as
    | {
        closest?: (selector: string) => Element | null;
        focus?: (options?: FocusOptions) => void;
      }
    | null
    | undefined;
  const dialogContainer =
    activeEl && typeof activeEl.closest === "function"
      ? activeEl.closest('[role="dialog"], [role="alertdialog"]')
      : null;
  const container: Pick<Node, "appendChild" | "removeChild"> = dialogContainer ?? doc.body;

  const textarea = doc.createElement("textarea");
  textarea.value = text;
  textarea.setAttribute("readonly", "");
  textarea.style.position = "fixed";
  textarea.style.top = "-9999px";
  textarea.style.left = "-9999px";
  textarea.style.opacity = "0";

  container.appendChild(textarea);
  try {
    textarea.focus();
    textarea.select();
    return typeof doc.execCommand === "function" ? doc.execCommand("copy") : false;
  } catch {
    return false;
  } finally {
    container.removeChild(textarea);
    if (activeEl && typeof activeEl.focus === "function") {
      try {
        activeEl.focus({ preventScroll: true });
      } catch {
        /* ignore focus restore failure */
      }
    }
  }
}

/* ---------- 平台快捷键与管理端动态基路径 ---------- */

export function formatShortcutKey(key: string, userAgent?: string): string {
  const ua = userAgent ?? (typeof navigator !== "undefined" ? navigator.userAgent : "");
  const isApple = /Mac|iPhone|iPad|iPod/i.test(ua);
  const upper = key.toUpperCase();
  return isApple ? `⌘${upper}` : `Ctrl ${upper}`;
}

export function resolveAdminBasePath(metaContent?: string | null, envBaseUrl?: string): string {
  const rawMeta =
    metaContent !== undefined
      ? metaContent
      : typeof document !== "undefined"
        ? document.querySelector<HTMLMetaElement>('meta[name="app-admin-base"]')?.content ?? null
        : null;

  const clean = (val: string) => {
    const trimmed = val.trim().replace(/\/+$/, "");
    if (!trimmed || trimmed === "." || trimmed === "__ADMIN_PATH__") return "";
    return trimmed.startsWith("/") ? trimmed : `/${trimmed}`;
  };

  if (rawMeta) {
    const fromMeta = clean(rawMeta);
    if (fromMeta) return fromMeta;
  }

  const metaEnv =
    typeof import.meta !== "undefined"
      ? (import.meta as { env?: { BASE_URL?: string } }).env
      : undefined;
  const rawEnv = envBaseUrl ?? metaEnv?.BASE_URL;
  if (rawEnv) {
    const fromEnv = clean(rawEnv);
    if (fromEnv && fromEnv !== "/") return fromEnv;
  }

  return "/console";
}

export const DEFAULT_SITE_NAME = "Pilot Gate";

export function resolveSiteName(metaContent?: string | null, envSiteName?: string): string {
  const rawMeta =
    metaContent !== undefined
      ? metaContent
      : typeof document !== "undefined"
        ? document.querySelector<HTMLMetaElement>('meta[name="app-site-name"]')?.content ?? null
        : null;

  const clean = (val: string | null | undefined): string => {
    const trimmed = val?.trim() ?? "";
    if (!trimmed || trimmed === "__SITE_NAME__") return "";
    return trimmed;
  };

  const fromMeta = clean(rawMeta);
  if (fromMeta) return fromMeta;

  const metaEnv =
    typeof import.meta !== "undefined"
      ? (import.meta as { env?: { VITE_SITE_NAME?: string } }).env
      : undefined;
  const fromEnv = clean(envSiteName ?? metaEnv?.VITE_SITE_NAME);
  if (fromEnv) return fromEnv;

  return DEFAULT_SITE_NAME;
}

export function formatBrandWordmark(siteName: string): string {
  return siteName === DEFAULT_SITE_NAME ? "PILOT GATE" : siteName;
}

export function resolveTurnstileSiteKey(
  metaContent?: string | null,
  envSiteKey?: string,
): string | null {
  const rawMeta =
    metaContent !== undefined
      ? metaContent
      : typeof document !== "undefined"
        ? document.querySelector<HTMLMetaElement>('meta[name="app-turnstile-site-key"]')?.content ??
          null
        : null;

  const clean = (val: string | null | undefined): string => {
    const trimmed = val?.trim() ?? "";
    if (!trimmed || trimmed === "__TURNSTILE_SITE_KEY__") return "";
    return trimmed;
  };

  const fromMeta = clean(rawMeta);
  if (fromMeta) return fromMeta;

  const metaEnv =
    typeof import.meta !== "undefined"
      ? (import.meta as { env?: { VITE_TURNSTILE_SITE_KEY?: string } }).env
      : undefined;
  const fromEnv = clean(envSiteKey ?? metaEnv?.VITE_TURNSTILE_SITE_KEY);
  return fromEnv || null;
}
