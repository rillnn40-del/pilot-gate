import type { LogsQueryFilter } from "@/shared/queryKeys";
import type { AvailableModelDto, UsageLogDto } from "@/shared/types";

export type LogStatusFilter = "all" | "ok" | "error";
export type LogScopeFilter = "mine" | "all";
export type LogsEmptyKind = "none" | "empty" | "filtered-empty";

export interface LogsUrlFilterState {
  /** 保留原始输入（含尾随空格，如 "gpt-4o "），仅在构建接口请求参数时执行 trim()。 */
  q: string;
  status: LogStatusFilter;
  model: string;
  scope: LogScopeFilter;
}

export interface ModelFilterOption {
  value: string;
  label: string;
  /** 当选中模型不在当前可见日志页中时标记为 true 并置顶保留，防止轮转后筛选静默丢失。 */
  isRetained: boolean;
}

export interface LogStatusPresentation {
  isError: boolean;
  badgeVariant: "ok" | "warn" | "err";
  statusLabel: string;
}

export const DEFAULT_LOGS_PAGE_LIMIT = 50;
export const MIN_DURATION_BAR_PERCENT = 2;

function isFinitePositive(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value > 0;
}

/**
 * 解析 URL 查询字符串为日志筛选状态：
 * - 搜索词 q 严格原样保留尾随空格（不调用 trim）；
 * - 非管理员强制钳制 scope = "mine"。
 */
export function parseLogsUrlSearch(searchStr: string, isAdmin: boolean): LogsUrlFilterState {
  const clean = searchStr.startsWith("?") ? searchStr.slice(1) : searchStr;
  const params = new URLSearchParams(clean);

  const q = params.get("q") ?? "";
  const rawStatus = params.get("status");
  const status: LogStatusFilter =
    rawStatus === "ok" || rawStatus === "error" ? rawStatus : "all";
  const model = (params.get("model") ?? "").trim();
  const rawScope = params.get("scope");
  const scope: LogScopeFilter = isAdmin && rawScope === "all" ? "all" : "mine";

  return { q, status, model, scope };
}

/**
 * 将日志筛选局部更新写回 URL 查询串（保留 __scenario 等无关查询参数，默认项自动省略）。
 */
export function buildLogsUrlSearch(
  currentSearchStr: string,
  patch: Partial<LogsUrlFilterState>,
  isAdmin: boolean,
): string {
  const current = parseLogsUrlSearch(currentSearchStr, isAdmin);
  const next: LogsUrlFilterState = {
    ...current,
    ...patch,
  };

  const clean = currentSearchStr.startsWith("?") ? currentSearchStr.slice(1) : currentSearchStr;
  const params = new URLSearchParams(clean);

  if (next.q.length > 0) {
    params.set("q", next.q);
  } else {
    params.delete("q");
  }

  if (next.status !== "all") {
    params.set("status", next.status);
  } else {
    params.delete("status");
  }

  const trimmedModel = next.model.trim();
  if (trimmedModel.length > 0) {
    params.set("model", trimmedModel);
  } else {
    params.delete("model");
  }

  if (isAdmin && next.scope === "all") {
    params.set("scope", "all");
  } else {
    params.delete("scope");
  }

  return params.toString();
}

export function hasActiveLogsFilter(filter: LogsUrlFilterState): boolean {
  return (
    filter.q.trim().length > 0 || filter.status !== "all" || filter.model.trim().length > 0
  );
}

/**
 * 转换为传给 queryKeys.logs(filters) 与 GET /api/logs 的标准化查询参数：
 * 搜索词在此处统一执行 trim()，确保输入尾随空格时不触发多余请求。
 */
export function toLogsApiQueryFilter(
  urlState: LogsUrlFilterState,
  isAdmin: boolean,
  limit: number = DEFAULT_LOGS_PAGE_LIMIT,
): LogsQueryFilter {
  const trimmedQ = urlState.q.trim();
  const trimmedModel = urlState.model.trim();
  const safeLimit = Math.min(100, Math.max(1, Math.trunc(limit)));

  return {
    ...(trimmedQ.length > 0 ? { q: trimmedQ } : {}),
    status: urlState.status,
    ...(trimmedModel.length > 0 ? { model: trimmedModel } : {}),
    scope: isAdmin ? urlState.scope : "mine",
    limit: safeLimit,
  };
}

/**
 * 计算当前可见日志行的最大耗时（毫秒）；无有效正数时返回 0。
 */
export function computeMaxVisibleDurationMs(
  items: readonly Pick<UsageLogDto, "durationMs">[],
): number {
  let maxMs = 0;
  for (const item of items) {
    if (isFinitePositive(item.durationMs) && item.durationMs > maxMs) {
      maxMs = item.durationMs;
    }
  }
  return maxMs;
}

/**
 * 计算行内耗时相对迷你条宽度百分比（0..100）：
 * - 全 0、负数或非有限值严格返回 0，杜绝 NaN；
 * - 任何正数耗时保底 2% 最小可见宽度，上限 100%。
 */
export function computeDurationBarPercent(
  durationMs: number | null | undefined,
  maxDurationMs: number,
): number {
  if (!isFinitePositive(durationMs) || !isFinitePositive(maxDurationMs)) {
    return 0;
  }
  const rawPercent = (durationMs / maxDurationMs) * 100;
  if (!Number.isFinite(rawPercent) || rawPercent <= 0) {
    return 0;
  }
  const clamped = Math.min(100, Math.max(MIN_DURATION_BAR_PERCENT, rawPercent));
  return Number(clamped.toFixed(2));
}

/**
 * 组装模型下拉筛选选项（L2 筛选器滞留保护）：
 * 若当前选中的模型因日志轮转不在最新可见日志列表中，临时固定在顶部，绝不静默丢失筛选条件。
 */
export function buildModelFilterOptions(params: {
  availableModels: readonly AvailableModelDto[];
  visibleLogs: readonly Pick<UsageLogDto, "model">[];
  selectedModel: string;
}): ModelFilterOption[] {
  const { availableModels, visibleLogs, selectedModel } = params;
  const trimmedSelected = selectedModel.trim();

  const visibleSet = new Set<string>();
  const orderedIds: string[] = [];
  const seen = new Set<string>();

  for (const log of visibleLogs) {
    const id = log.model.trim();
    if (!id) continue;
    visibleSet.add(id);
    if (!seen.has(id)) {
      seen.add(id);
      orderedIds.push(id);
    }
  }

  for (const avail of availableModels) {
    const id = avail.modelId.trim();
    if (id && !seen.has(id)) {
      seen.add(id);
      orderedIds.push(id);
    }
  }

  const options: ModelFilterOption[] = [];

  if (trimmedSelected.length > 0 && !visibleSet.has(trimmedSelected)) {
    options.push({
      value: trimmedSelected,
      label: `${trimmedSelected}（当前筛选 · 滞留保留）`,
      isRetained: true,
    });
  }

  for (const id of orderedIds) {
    if (trimmedSelected.length > 0 && id === trimmedSelected && !visibleSet.has(trimmedSelected)) {
      continue;
    }
    options.push({
      value: id,
      label: id,
      isRetained: false,
    });
  }

  return options;
}

/**
 * 合并后台轮询刷新的首页记录与键集游标追加加载的历史记录：
 * 按 id 去重（首页新快照优先）并保持严格 (createdAtMs DESC, id DESC) 顺序。
 */
export function mergeLogPages(
  headItems: readonly UsageLogDto[],
  appendedItems: readonly UsageLogDto[],
): UsageLogDto[] {
  const byId = new Map<string, UsageLogDto>();
  for (const item of headItems) {
    byId.set(item.id, item);
  }
  for (const item of appendedItems) {
    if (!byId.has(item.id)) {
      byId.set(item.id, item);
    }
  }

  const combined = Array.from(byId.values());
  combined.sort((a, b) =>
    b.createdAtMs !== a.createdAtMs ? b.createdAtMs - a.createdAtMs : b.id.localeCompare(a.id),
  );
  return combined;
}

export function resolveLogsEmptyKind(params: {
  itemCount: number;
  hasActiveFilter: boolean;
  todayRequests?: number | null | undefined;
}): LogsEmptyKind {
  if (params.itemCount > 0) {
    return "none";
  }
  if (
    params.hasActiveFilter ||
    (typeof params.todayRequests === "number" &&
      Number.isFinite(params.todayRequests) &&
      params.todayRequests > 0)
  ) {
    return "filtered-empty";
  }
  return "empty";
}

export function resolveLogStatusPresentation(
  statusCode: number,
  _errorCode: string | null,
): LogStatusPresentation {
  if (statusCode >= 200 && statusCode < 400) {
    return {
      isError: false,
      badgeVariant: "ok",
      statusLabel: `${statusCode} OK`,
    };
  }
  if (statusCode === 429) {
    return {
      isError: true,
      badgeVariant: "warn",
      statusLabel: `${statusCode}`,
    };
  }
  return {
    isError: true,
    badgeVariant: "err",
    statusLabel: `${statusCode}`,
  };
}
