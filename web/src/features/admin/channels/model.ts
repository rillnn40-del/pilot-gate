import type { ChannelDto, ChannelKeyDto, ChannelProtocol } from "../../../shared/types";

export type ChannelStatusFilter = "all" | "healthy" | "cooling" | "disabled";

export interface ChannelFilterCriteria {
  query: string;
  status: ChannelStatusFilter;
}

export interface ChannelHealthSummary {
  totalKeys: number;
  enabledKeys: number;
  healthyKeys: number;
  coolingKeys: number;
  disabledKeys: number;
  healthRatioLabel: string;
  isRoutable: boolean;
  coolingKeyItems: ChannelKeyDto[];
}

export interface ChannelsFleetSummary {
  totalChannels: number;
  routableChannels: number;
  disabledChannels: number;
  coolingChannels: number;
  totalKeys: number;
  healthyKeys: number;
  coolingKeys: number;
}

export type ParseModelMapResult =
  | { ok: true; value: Record<string, string> }
  | { ok: false; error: string };

function isFiniteTimestamp(val: unknown): val is number {
  return typeof val === "number" && Number.isFinite(val);
}

/**
 * 判断单枚号池密钥当前是否仍处于冷却退避期（基于校准后的服务端时钟 nowMs）。
 */
export function isKeyInCooldown(
  key: Pick<ChannelKeyDto, "cooldownUntilMs">,
  nowMs: number,
): boolean {
  if (!isFiniteTimestamp(key.cooldownUntilMs) || !isFiniteTimestamp(nowMs)) {
    return false;
  }
  return key.cooldownUntilMs > nowMs;
}

/**
 * 计算剩余冷却秒数（向上取整，非正值或空值单调钳制为 0）。
 */
export function getCooldownRemainingSec(
  cooldownUntilMs: number | null | undefined,
  nowMs: number,
): number {
  if (!isFiniteTimestamp(cooldownUntilMs) || !isFiniteTimestamp(nowMs)) {
    return 0;
  }
  const diffMs = cooldownUntilMs - nowMs;
  if (diffMs <= 0) {
    return 0;
  }
  return Math.max(1, Math.ceil(diffMs / 1000));
}

/**
 * 格式化剩余冷却秒数文案（L2 缺失/未冷却统一显 "—"）。
 */
export function formatCooldownSec(
  cooldownUntilMs: number | null | undefined,
  nowMs: number,
): string {
  const sec = getCooldownRemainingSec(cooldownUntilMs, nowMs);
  return sec > 0 ? `${sec}s` : "—";
}

/**
 * 格式化优先级像素短码（仅拉丁字母与整数，严守 Sunset Paper 11px 像素字体契约）。
 */
export function formatPriorityCode(priority: number): string {
  const safe = Number.isFinite(priority) ? Math.max(1, Math.trunc(priority)) : 1;
  return `P${safe}`;
}

/**
 * 聚合单个渠道的号池健康指标与冷却异常明细。
 */
export function summarizeChannelHealth(channel: ChannelDto, nowMs: number): ChannelHealthSummary {
  let enabledKeys = 0;
  let healthyKeys = 0;
  let disabledKeys = 0;
  const coolingKeyItems: ChannelKeyDto[] = [];

  for (const key of channel.keys) {
    const cooling = isKeyInCooldown(key, nowMs);
    if (cooling) {
      coolingKeyItems.push(key);
    }
    if (!key.enabled) {
      disabledKeys += 1;
      continue;
    }
    enabledKeys += 1;
    if (!cooling) {
      healthyKeys += 1;
    }
  }

  const totalKeys = channel.keys.length;
  return {
    totalKeys,
    enabledKeys,
    healthyKeys,
    coolingKeys: coolingKeyItems.length,
    disabledKeys,
    healthRatioLabel: `${healthyKeys}/${totalKeys} 健康`,
    isRoutable: channel.enabled && healthyKeys > 0,
    coolingKeyItems,
  };
}

/**
 * 聚合全局渠道舰队健康统计（供顶部概览徽标与分段计数器使用）。
 */
export function summarizeChannelsFleet(
  channels: readonly ChannelDto[],
  nowMs: number,
): ChannelsFleetSummary {
  let routableChannels = 0;
  let disabledChannels = 0;
  let coolingChannels = 0;
  let totalKeys = 0;
  let healthyKeys = 0;
  let coolingKeys = 0;

  for (const ch of channels) {
    const health = summarizeChannelHealth(ch, nowMs);
    if (!ch.enabled) {
      disabledChannels += 1;
    } else if (health.isRoutable) {
      routableChannels += 1;
    }
    if (health.coolingKeys > 0) {
      coolingChannels += 1;
    }
    totalKeys += health.totalKeys;
    healthyKeys += health.healthyKeys;
    coolingKeys += health.coolingKeys;
  }

  return {
    totalChannels: channels.length,
    routableChannels,
    disabledChannels,
    coolingChannels,
    totalKeys,
    healthyKeys,
    coolingKeys,
  };
}

/**
 * 按 priority 升序（P1 优先）、weight 降序、createdAtMs 升序稳定排序（启停切换时不跳卡片位置）。
 */
export function sortChannels(channels: readonly ChannelDto[]): ChannelDto[] {
  return [...channels].sort((a, b) => {
    if (a.priority !== b.priority) return a.priority - b.priority;
    if (a.weight !== b.weight) return b.weight - a.weight;
    if (a.createdAtMs !== b.createdAtMs) return a.createdAtMs - b.createdAtMs;
    return a.id.localeCompare(b.id);
  });
}

function matchesChannelQuery(channel: ChannelDto, trimmedLowerQuery: string): boolean {
  if (!trimmedLowerQuery) return true;
  if (channel.name.toLowerCase().includes(trimmedLowerQuery)) return true;
  if (channel.baseUrl.toLowerCase().includes(trimmedLowerQuery)) return true;
  if (channel.upstreamProtocol.toLowerCase().includes(trimmedLowerQuery)) return true;
  if (formatPriorityCode(channel.priority).toLowerCase() === trimmedLowerQuery) return true;

  for (const [logical, upstream] of Object.entries(channel.modelMap)) {
    if (
      logical.toLowerCase().includes(trimmedLowerQuery) ||
      upstream.toLowerCase().includes(trimmedLowerQuery)
    ) {
      return true;
    }
  }

  for (const key of channel.keys) {
    if (
      key.label.toLowerCase().includes(trimmedLowerQuery) ||
      key.keyMask.toLowerCase().includes(trimmedLowerQuery)
    ) {
      return true;
    }
  }

  return false;
}

/**
 * 过滤并稳定排序渠道列表（输入框原样保留尾随空格，仅在此处 trim）。
 */
export function filterChannels(
  channels: readonly ChannelDto[],
  criteria: ChannelFilterCriteria,
  nowMs: number,
): ChannelDto[] {
  const q = criteria.query.trim().toLowerCase();
  const sorted = sortChannels(channels);

  return sorted.filter((channel) => {
    if (!matchesChannelQuery(channel, q)) {
      return false;
    }
    if (criteria.status === "all") {
      return true;
    }
    const health = summarizeChannelHealth(channel, nowMs);
    if (criteria.status === "disabled") {
      return !channel.enabled;
    }
    if (criteria.status === "cooling") {
      return health.coolingKeys > 0;
    }
    // status === "healthy"：已启用、至少 1 枚健康 Key 且无冷却异常
    return health.isRoutable && health.coolingKeys === 0;
  });
}

/**
 * 将 modelMap 序列化为稳定的多行文本（`logicalModel = upstreamModel`）。
 */
export function serializeModelMapText(modelMap: Record<string, string>): string {
  const entries = Object.entries(modelMap).sort(([a], [b]) => a.localeCompare(b));
  return entries.map(([logical, upstream]) => `${logical} = ${upstream}`).join("\n");
}

/**
 * 解析管理员编辑的 modelMap 文本：
 * - 支持空文本（返回 `{}`，表示透传下游模型名）；
 * - 支持直接粘贴 JSON 对象 `{ "gpt-4o": "gpt-4o-2024-11-20" }`；
 * - 支持逐行 `逻辑模型 = 上游模型` 或 `逻辑模型 -> 上游模型`（忽略空行与 `#` 注释，安全兼容含 `:` 的模型 Tag）。
 */
export function parseModelMapText(raw: string): ParseModelMapResult {
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return { ok: true, value: {} };
  }

  if (trimmed.startsWith("{")) {
    let parsedJson: unknown;
    try {
      parsedJson = JSON.parse(trimmed) as unknown;
    } catch {
      return { ok: false, error: "JSON 格式无效，请检查引号或改用「逻辑模型 = 上游模型」逐行格式" };
    }
    if (!parsedJson || typeof parsedJson !== "object" || Array.isArray(parsedJson)) {
      return { ok: false, error: "模型映射 JSON 必须为键值对象" };
    }
    const result: Record<string, string> = {};
    for (const [k, v] of Object.entries(parsedJson)) {
      const key = k.trim();
      if (!key || typeof v !== "string" || !v.trim()) {
        return { ok: false, error: `模型映射项「${k || "空键"}」的目标模型名必须为非空字符串` };
      }
      result[key] = v.trim();
    }
    return { ok: true, value: result };
  }

  const result: Record<string, string> = {};
  const lines = raw.split(/\r?\n/);

  for (let i = 0; i < lines.length; i += 1) {
    const line = (lines[i] ?? "").trim();
    if (line.length === 0 || line.startsWith("#")) {
      continue;
    }

    const eqIdx = line.indexOf("=");
    const arrowIdx = line.indexOf("->");

    let logical = "";
    let upstream = "";

    if (arrowIdx >= 0 && (eqIdx < 0 || arrowIdx < eqIdx)) {
      logical = line.slice(0, arrowIdx).trim();
      upstream = line.slice(arrowIdx + 2).trim();
    } else if (eqIdx >= 0) {
      logical = line.slice(0, eqIdx).trim();
      upstream = line.slice(eqIdx + 1).trim();
    } else {
      return {
        ok: false,
        error: `第 ${i + 1} 行格式无效：请使用「逻辑模型 = 上游模型」格式`,
      };
    }

    if (!logical || !upstream) {
      return {
        ok: false,
        error: `第 ${i + 1} 行缺少逻辑模型名或上游目标模型名`,
      };
    }

    if (Object.prototype.hasOwnProperty.call(result, logical)) {
      return {
        ok: false,
        error: `第 ${i + 1} 行存在重复的逻辑模型名「${logical}」`,
      };
    }

    result[logical] = upstream;
  }

  return { ok: true, value: result };
}

export function areModelMapsEqual(
  a: Record<string, string>,
  b: Record<string, string>,
): boolean {
  const keysA = Object.keys(a);
  const keysB = Object.keys(b);
  if (keysA.length !== keysB.length) return false;
  for (const k of keysA) {
    if (!Object.prototype.hasOwnProperty.call(b, k) || a[k] !== b[k]) {
      return false;
    }
  }
  return true;
}

/**
 * 统计 react-hook-form `formState.dirtyFields` 中已修改的叶子字段数量（供 L2 脏表单三联徽标展示）。
 */
export function countDirtyFields(dirtyFields: unknown): number {
  if (dirtyFields === true) return 1;
  if (!dirtyFields || typeof dirtyFields !== "object") return 0;
  if (Array.isArray(dirtyFields)) {
    return dirtyFields.reduce<number>((sum, item) => sum + countDirtyFields(item), 0);
  }
  let count = 0;
  for (const val of Object.values(dirtyFields)) {
    count += countDirtyFields(val);
  }
  return count;
}

/**
 * 当渠道接口协议为 OpenAI 兼容且 Base URL 为合法 HTTP(S) 根路径（无 /v1 等子路径）时返回 true，
 * 用于在输入框下方给出温和防 404 提醒。
 */
export function shouldWarnMissingOpenAiV1Path(
  protocol: ChannelProtocol,
  rawBaseUrl: string,
): boolean {
  if (protocol !== "openai") return false;
  const trimmed = rawBaseUrl.trim();
  if (!trimmed || trimmed.startsWith("mock://")) return false;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return false;
    return parsed.pathname === "" || parsed.pathname === "/";
  } catch {
    return false;
  }
}
