/**
 * Playground 7 态流式调试台纯领域层：
 * - 7 态状态机转换（idle | connecting | streaming | ok | error | stopped | interrupted）
 * - 跨 TCP chunk 半行拼接 SSE 帧解析器（未收到 done/error 且非主动停止严格判 interrupted）
 * - 零内联 HTML 拼接的结构化语法分词器（cURL + Python OpenAI SDK，强制掩码脱敏）
 * - 元信息胶囊计算（无值字段不占位、严禁产出 NaN）
 *
 * 零 DOM / 零 React 依赖，所有输入通过参数注入，便于确定性红绿单测。
 */

import {
  formatInteger,
  formatLatencyMs,
  formatNanoUsd,
  resolveSiteName,
} from "../../shared/format";
import type {
  ApiErrorCode,
  AvailableModelDto,
  PlaygroundDeltaEvent,
  PlaygroundDoneEvent,
  PlaygroundErrorEvent,
  PlaygroundMessageDto,
  PlaygroundMetaEvent,
  PlaygroundRequest,
  VirtualKeyDto,
} from "../../shared/types";

export type PlaygroundPhase =
  | "idle"
  | "connecting"
  | "streaming"
  | "ok"
  | "error"
  | "stopped"
  | "interrupted";

export type CredentialMode = "keyId" | "rawKey";

export type CodeSnippetLang = "curl" | "python" | "claude-curl" | "anthropic-python";

export type CodeTokenKind = "plain" | "str" | "key" | "kw" | "flag";

export interface CodeToken {
  kind: CodeTokenKind;
  text: string;
}

export interface PlaygroundDraft {
  model: string;
  credentialMode: CredentialMode;
  virtualKeyId: string;
  rawApiKey: string;
  maxTokens: number;
  temperature: number;
  stream: boolean;
  systemPrompt: string;
  userPrompt: string;
}

export type PlaygroundErrorCode = ApiErrorCode | "STREAM_INTERRUPTED" | "PARSE_ERROR";

export interface PlaygroundErrorDetail {
  code: PlaygroundErrorCode;
  message: string;
  status?: number;
  retryAfterSec?: number;
  requestId?: string;
}

export interface PlaygroundRunState {
  phase: PlaygroundPhase;
  requestId: string | null;
  serverNowMs: number | null;
  model: string | null;
  keyMask: string | null;
  content: string;
  reasoning: string;
  metrics: PlaygroundDoneEvent | null;
  error: PlaygroundErrorDetail | null;
  startedAtMs: number | null;
}

export type PlaygroundRunAction =
  | {
      type: "START";
      model: string;
      keyMask: string | null;
      nowMs: number;
    }
  | {
      type: "META";
      payload: PlaygroundMetaEvent;
    }
  | {
      type: "DELTA_BATCH";
      batch: readonly PlaygroundDeltaEvent[];
    }
  | {
      type: "DONE";
      payload: PlaygroundDoneEvent;
    }
  | {
      type: "ERROR";
      error: PlaygroundErrorDetail;
    }
  | {
      type: "STOP";
    }
  | {
      type: "STREAM_CLOSED";
      reason?: string;
    }
  | {
      type: "RESET";
    };

export interface PhaseBadgeMeta {
  variant: "neutral" | "ok" | "warn" | "err" | "outline";
  dot: boolean;
  pixel: boolean;
  label: string;
  summary: string;
}

export interface MetadataCapsule {
  id: "ttft" | "duration" | "tps" | "keyMask" | "model" | "tokens" | "cost" | "requestId";
  label: string;
  value: string;
  tone?: "default" | "ok" | "warn";
}

/* ---------- 默认草稿与初始状态构造 ---------- */

export const DEFAULT_MAX_TOKENS = 1024;
export const DEFAULT_TEMPERATURE = 0.7;
export const DEFAULT_SYSTEM_PROMPT = "你是一名严谨简洁的软件架构师，回答直接给出结论与关键依据。";
export const DEFAULT_USER_PROMPT = "请用三句话介绍 Pilot Gate 多协议网关的核心特性与使用方式。";

export function getDefaultUserPrompt(siteName = resolveSiteName()): string {
  return `请用三句话介绍 ${siteName} 多协议网关的核心特性与使用方式。`;
}

export function createDefaultPlaygroundDraft(defaultModel = "gpt-6.2-sol"): PlaygroundDraft {
  return {
    model: defaultModel,
    credentialMode: "keyId",
    virtualKeyId: "",
    rawApiKey: "",
    maxTokens: DEFAULT_MAX_TOKENS,
    temperature: DEFAULT_TEMPERATURE,
    stream: true,
    systemPrompt: DEFAULT_SYSTEM_PROMPT,
    userPrompt: getDefaultUserPrompt(),
  };
}

export function createInitialRunState(): PlaygroundRunState {
  return {
    phase: "idle",
    requestId: null,
    serverNowMs: null,
    model: null,
    keyMask: null,
    content: "",
    reasoning: "",
    metrics: null,
    error: null,
    startedAtMs: null,
  };
}

function isFiniteNonNeg(val: unknown): val is number {
  return typeof val === "number" && Number.isFinite(val) && val >= 0;
}

/* ---------- 7 态纯状态机转换 ---------- */

export function transitionRunState(
  state: PlaygroundRunState,
  action: PlaygroundRunAction,
): PlaygroundRunState {
  switch (action.type) {
    case "START":
      return {
        phase: "connecting",
        requestId: null,
        serverNowMs: null,
        model: action.model,
        keyMask: action.keyMask,
        content: "",
        reasoning: "",
        metrics: null,
        error: null,
        startedAtMs: action.nowMs,
      };

    case "META": {
      if (state.phase !== "connecting" && state.phase !== "streaming") {
        return state;
      }
      return {
        ...state,
        requestId: action.payload.requestId || state.requestId,
        serverNowMs: isFiniteNonNeg(action.payload.serverNowMs)
          ? action.payload.serverNowMs
          : state.serverNowMs,
        model: action.payload.model || state.model,
        keyMask: action.payload.keyMask || state.keyMask,
      };
    }

    case "DELTA_BATCH": {
      if (state.phase !== "connecting" && state.phase !== "streaming") {
        return state;
      }
      if (action.batch.length === 0) {
        return state;
      }
      let nextContent = state.content;
      let nextReasoning = state.reasoning;
      let hasDelta = false;
      for (const item of action.batch) {
        if (typeof item.content === "string" && item.content.length > 0) {
          nextContent += item.content;
          hasDelta = true;
        }
        if (typeof item.reasoning === "string" && item.reasoning.length > 0) {
          nextReasoning += item.reasoning;
          hasDelta = true;
        }
      }
      return {
        ...state,
        phase: hasDelta ? "streaming" : state.phase,
        content: nextContent,
        reasoning: nextReasoning,
      };
    }

    case "DONE": {
      if (state.phase === "stopped" || state.phase === "error") {
        return state;
      }
      return {
        ...state,
        phase: "ok",
        metrics: action.payload,
        error: null,
      };
    }

    case "ERROR": {
      if (state.phase === "stopped") {
        return state;
      }
      return {
        ...state,
        phase: "error",
        requestId: action.error.requestId ?? state.requestId,
        error: action.error,
      };
    }

    case "STOP": {
      if (state.phase !== "connecting" && state.phase !== "streaming") {
        return state;
      }
      return {
        ...state,
        phase: "stopped",
        error: null,
      };
    }

    case "STREAM_CLOSED": {
      // 仅当流已进入终态（ok / error / stopped / idle）时保持原状态；
      // 若仍处于 connecting 或 streaming（未收到 done 也未收到 error 且非主动停止），严格判定为 interrupted！
      if (
        state.phase === "ok" ||
        state.phase === "error" ||
        state.phase === "stopped" ||
        state.phase === "idle" ||
        state.phase === "interrupted"
      ) {
        return state;
      }
      return {
        ...state,
        phase: "interrupted",
        error: {
          code: "STREAM_INTERRUPTED",
          message:
            action.reason ??
            "SSE 响应流在收到完成帧（done）前异常闭合，已完整保留当前已接收的内容。",
          requestId: state.requestId ?? undefined,
        },
      };
    }

    case "RESET":
      return createInitialRunState();
  }
}

/**
 * 第一段：7 态头部状态徽标映射（遵守 sunset-paper-ui 规则 #1 禁渐变表状态，规则 #6 pixel 仅排拉丁与数字）。
 */
export function getPhaseBadgeMeta(state: PlaygroundRunState): PhaseBadgeMeta {
  switch (state.phase) {
    case "idle":
      return {
        variant: "neutral",
        dot: true,
        pixel: false,
        label: "就绪",
        summary: "选择模型与虚拟子密钥后发起在线联调",
      };
    case "connecting":
      return {
        variant: "warn",
        dot: true,
        pixel: false,
        label: "连接中等待首包",
        summary: "正在建立同源流式通道并等待上游首个 Token…",
      };
    case "streaming":
      return {
        variant: "ok",
        dot: true,
        pixel: false,
        label: "流式生成中",
        summary: "已建立 SSE 通道，正按渲染帧合并增量输出…",
      };
    case "ok":
      return {
        variant: "ok",
        dot: false,
        pixel: true,
        label: "200 OK",
        summary: "流式响应与纳美元原子结算已完成",
      };
    case "error": {
      const status = state.error?.status;
      const isRateLimit = status === 429 || state.error?.code === "RATE_LIMITED";
      const codeSuffix =
        typeof status === "number" && Number.isFinite(status)
          ? String(status)
          : (state.error?.code ?? "异常");
      return {
        variant: isRateLimit ? "warn" : "err",
        dot: true,
        pixel: false,
        label: `错误 ${codeSuffix}`,
        summary: isRateLimit ? "触发速率或配额限制" : "网关或上游返回异常响应",
      };
    }
    case "stopped":
      return {
        variant: "neutral",
        dot: true,
        pixel: false,
        label: "已手动停止",
        summary: "已主动中止流连接，当前已收到的正文完整保留",
      };
    case "interrupted":
      return {
        variant: "err",
        dot: true,
        pixel: false,
        label: "连接异常中断",
        summary: "底层流未正常收尾即断开，已保留部分响应正文",
      };
  }
}

/* ---------- 跨 TCP chunk 增量 SSE 帧解析器 ---------- */

export type RawSseItem =
  | { kind: "comment"; comment: string }
  | { kind: "event"; event: string; data: string };

export interface SseFlushResult {
  frames: RawSseItem[];
  hadTrailingIncompleteFrame: boolean;
}

export interface SseFrameParser {
  feed: (chunk: string) => RawSseItem[];
  flush: () => SseFlushResult;
}

export function createSseFrameParser(): SseFrameParser {
  let lineBuffer = "";
  let currentEvent = "message";
  let dataLines: string[] = [];

  function processLine(line: string, out: RawSseItem[]): void {
    if (line === "") {
      if (dataLines.length > 0) {
        out.push({
          kind: "event",
          event: currentEvent,
          data: dataLines.join("\n"),
        });
      }
      currentEvent = "message";
      dataLines = [];
      return;
    }

    if (line.startsWith(":")) {
      out.push({
        kind: "comment",
        comment: line.slice(1).trim(),
      });
      return;
    }

    const colonIdx = line.indexOf(":");
    const field = colonIdx >= 0 ? line.slice(0, colonIdx) : line;
    const rawValue = colonIdx >= 0 ? line.slice(colonIdx + 1) : "";
    // WHATWG SSE 规范：冒号后若紧跟单个空格，仅剥离首个空格
    const value = rawValue.startsWith(" ") ? rawValue.slice(1) : rawValue;

    if (field === "event") {
      currentEvent = value.trim() || "message";
    } else if (field === "data") {
      dataLines.push(value);
    }
  }

  return {
    feed(chunk: string): RawSseItem[] {
      if (!chunk) return [];
      lineBuffer += chunk;

      // 若当前块恰好以 '\r' 结尾，暂留该 '\r' 等待下一块首字节是否为 '\n'，防止 '\r\n' 跨块拆成两次空行！
      let holdTrailingCr = false;
      if (lineBuffer.endsWith("\r")) {
        holdTrailingCr = true;
        lineBuffer = lineBuffer.slice(0, -1);
      }

      const normalized = lineBuffer.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
      const parts = normalized.split("\n");
      const remainder = parts.pop() ?? "";
      lineBuffer = holdTrailingCr ? `${remainder}\r` : remainder;

      const emitted: RawSseItem[] = [];
      for (const line of parts) {
        processLine(line, emitted);
      }
      return emitted;
    },

    flush(): SseFlushResult {
      const normalized = lineBuffer.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
      lineBuffer = "";
      const hasUnfinishedBuffer = normalized.trim().length > 0;
      const hasUnflushedEvent = dataLines.length > 0 || currentEvent !== "message";
      currentEvent = "message";
      dataLines = [];
      return {
        frames: [],
        hadTrailingIncompleteFrame: hasUnfinishedBuffer || hasUnflushedEvent,
      };
    },
  };
}

export type DecodedPlaygroundFrame =
  | { type: "comment"; comment: string }
  | { type: "meta"; payload: PlaygroundMetaEvent }
  | { type: "delta"; payload: PlaygroundDeltaEvent }
  | { type: "done"; payload: PlaygroundDoneEvent }
  | { type: "error"; payload: PlaygroundErrorEvent }
  | { type: "unknown"; event: string; rawData: string }
  | { type: "parse_error"; event: string; rawData: string };

export function decodePlaygroundSseFrame(item: RawSseItem): DecodedPlaygroundFrame {
  if (item.kind === "comment") {
    return { type: "comment", comment: item.comment };
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(item.data) as unknown;
  } catch {
    return { type: "parse_error", event: item.event, rawData: item.data };
  }

  if (!parsed || typeof parsed !== "object") {
    return { type: "parse_error", event: item.event, rawData: item.data };
  }

  const obj = parsed as Record<string, unknown>;

  switch (item.event) {
    case "meta": {
      if (typeof obj.requestId !== "string" || typeof obj.model !== "string") {
        return { type: "parse_error", event: item.event, rawData: item.data };
      }
      return {
        type: "meta",
        payload: {
          requestId: obj.requestId,
          serverNowMs: typeof obj.serverNowMs === "number" ? obj.serverNowMs : 0,
          model: obj.model,
          keyMask: typeof obj.keyMask === "string" ? obj.keyMask : "",
        },
      };
    }

    case "delta": {
      const content = typeof obj.content === "string" ? obj.content : undefined;
      const reasoning = typeof obj.reasoning === "string" ? obj.reasoning : undefined;
      return {
        type: "delta",
        payload: {
          ...(content !== undefined ? { content } : {}),
          ...(reasoning !== undefined ? { reasoning } : {}),
        },
      };
    }

    case "done": {
      if (
        typeof obj.durationMs !== "number" ||
        typeof obj.promptTokens !== "number" ||
        typeof obj.completionTokens !== "number" ||
        typeof obj.costNanoUsd !== "number"
      ) {
        return { type: "parse_error", event: item.event, rawData: item.data };
      }
      return {
        type: "done",
        payload: {
          ttftMs: typeof obj.ttftMs === "number" ? obj.ttftMs : 0,
          durationMs: obj.durationMs,
          promptTokens: obj.promptTokens,
          cachedTokens:
            typeof obj.cachedTokens === "number" && Number.isFinite(obj.cachedTokens)
              ? Math.max(0, Math.trunc(obj.cachedTokens))
              : 0,
          completionTokens: obj.completionTokens,
          isEstimatedUsage: Boolean(obj.isEstimatedUsage),
          costNanoUsd: obj.costNanoUsd,
          tps: typeof obj.tps === "number" ? obj.tps : 0,
          balanceAfterNanoUsd:
            typeof obj.balanceAfterNanoUsd === "number" ? obj.balanceAfterNanoUsd : 0,
        },
      };
    }

    case "error": {
      const retryAfterSec =
        typeof obj.retryAfterSec === "number" && Number.isFinite(obj.retryAfterSec)
          ? obj.retryAfterSec
          : undefined;
      return {
        type: "error",
        payload: {
          code: (typeof obj.code === "string" ? obj.code : "INTERNAL_ERROR") as ApiErrorCode,
          message: typeof obj.message === "string" ? obj.message : "流式请求返回异常",
          status: typeof obj.status === "number" && Number.isFinite(obj.status) ? obj.status : 500,
          ...(retryAfterSec !== undefined ? { retryAfterSec } : {}),
        },
      };
    }

    default:
      return { type: "unknown", event: item.event, rawData: item.data };
  }
}

/* ---------- 第四段：元信息胶囊计算（无值不占位、禁 NaN） ---------- */

export function buildMetadataCapsules(state: PlaygroundRunState): MetadataCapsule[] {
  if (state.phase === "idle") {
    return [];
  }

  const capsules: MetadataCapsule[] = [];
  const m = state.metrics;

  if (m && isFiniteNonNeg(m.ttftMs)) {
    const formatted = formatLatencyMs(m.ttftMs);
    if (formatted !== "—") {
      capsules.push({ id: "ttft", label: "TTFT", value: formatted });
    }
  }

  if (m && isFiniteNonNeg(m.durationMs)) {
    const formatted = formatLatencyMs(m.durationMs);
    if (formatted !== "—") {
      capsules.push({ id: "duration", label: "总耗时", value: formatted });
    }
  }

  if (m && isFiniteNonNeg(m.tps)) {
    capsules.push({ id: "tps", label: "TPS", value: `${m.tps.toFixed(1)} tok/s` });
  }

  if (state.keyMask && state.keyMask.trim().length > 0) {
    capsules.push({ id: "keyMask", label: "子 Key", value: state.keyMask.trim() });
  }

  if (state.model && state.model.trim().length > 0) {
    capsules.push({ id: "model", label: "模型", value: state.model.trim() });
  }

  if (m && isFiniteNonNeg(m.promptTokens) && isFiniteNonNeg(m.completionTokens)) {
    const modeTag = m.isEstimatedUsage ? "兜底估算" : "精确统计";
    const cachedSuffix =
      isFiniteNonNeg(m.cachedTokens) && m.cachedTokens > 0
        ? ` · 缓存 ${formatInteger(m.cachedTokens)}`
        : "";
    capsules.push({
      id: "tokens",
      label: "Tokens",
      value: `入 ${formatInteger(m.promptTokens)}${cachedSuffix} / 出 ${formatInteger(m.completionTokens)}（${modeTag}）`,
      tone: m.isEstimatedUsage ? "warn" : "default",
    });
  }

  if (m && isFiniteNonNeg(m.costNanoUsd)) {
    const costStr = formatNanoUsd(m.costNanoUsd, {
      minimumFractionDigits: 2,
      maximumFractionDigits: 6,
    });
    if (costStr !== "—") {
      capsules.push({ id: "cost", label: "本次实扣", value: costStr, tone: "ok" });
    }
  }

  if (state.requestId && state.requestId.trim().length > 0) {
    capsules.push({ id: "requestId", label: "Req ID", value: state.requestId.trim() });
  }

  return capsules;
}

/* ---------- 凭据过滤、脱敏掩码与请求载荷校验 ---------- */

export function resolveUsableVirtualKeys(
  keys: readonly VirtualKeyDto[],
  nowMs: number,
): VirtualKeyDto[] {
  return keys.filter(
    (k) => k.enabled && (k.expiresAtMs === null || (Number.isFinite(k.expiresAtMs) && k.expiresAtMs > nowMs)),
  );
}

/**
 * 预览区强制脱敏掩码生成（如 sk-pilot-7f3a...9c1d），严禁把用户粘贴的完整明文渲染进代码预览 DOM。
 */
export function maskApiKeyForPreview(rawOrMask: string | null | undefined): string {
  const trimmed = (rawOrMask ?? "").trim();
  if (!trimmed) {
    return "sk-pilot-xxxx...xxxx";
  }
  if (trimmed.includes("...") || trimmed.includes("••")) {
    return trimmed;
  }
  if (trimmed.startsWith("sk-pilot-") && trimmed.length >= 18) {
    return `${trimmed.slice(0, 13)}...${trimmed.slice(-4)}`;
  }
  if (trimmed.length > 12) {
    return `${trimmed.slice(0, 6)}...${trimmed.slice(-4)}`;
  }
  return `sk-pilot-••••${trimmed.slice(-4).padStart(4, "x")}`;
}

export interface DraftValidationResult {
  valid: boolean;
  reason: string | null;
}

export function validatePlaygroundDraft(
  draft: PlaygroundDraft,
  usableKeys: readonly VirtualKeyDto[],
): DraftValidationResult {
  if (!draft.model.trim()) {
    return { valid: false, reason: "请先选择或输入目标模型 ID" };
  }

  if (draft.credentialMode === "keyId") {
    if (usableKeys.length === 0) {
      return {
        valid: false,
        reason: "当前暂无启用中的虚拟子 Key，请先创建子 Key 或切换为粘贴明文模式",
      };
    }
    const selected = usableKeys.find((k) => k.id === draft.virtualKeyId);
    if (!selected) {
      return { valid: false, reason: "请选择一个启用中的虚拟子 Key" };
    }
  } else {
    const raw = draft.rawApiKey.trim();
    if (!raw) {
      return { valid: false, reason: "请粘贴临时 sk-pilot-... 明文子密钥" };
    }
    if (!raw.startsWith("sk-pilot-")) {
      return { valid: false, reason: "虚拟子密钥格式须以 sk-pilot- 开头" };
    }
  }

  if (!draft.userPrompt.trim()) {
    return { valid: false, reason: "请输入用户提示词（User Prompt）后发送" };
  }

  return { valid: true, reason: null };
}

export function buildMessagesFromDraft(draft: PlaygroundDraft): PlaygroundMessageDto[] {
  const messages: PlaygroundMessageDto[] = [];
  const sys = draft.systemPrompt.trim();
  if (sys.length > 0) {
    messages.push({ role: "system", content: sys });
  }
  const usr = draft.userPrompt.trim();
  messages.push({
    role: "user",
    content: usr.length > 0 ? usr : "Hello",
  });
  return messages;
}

export function buildPlaygroundRequest(
  draft: PlaygroundDraft,
  fallbackModel?: string,
  overrides?: { maxTokens?: number; temperature?: number },
): PlaygroundRequest {
  const model = draft.model.trim() || fallbackModel || "gpt-4o-mini";
  const maxTokens = overrides?.maxTokens ?? draft.maxTokens;
  const temperature = overrides?.temperature ?? draft.temperature;

  const base: PlaygroundRequest = {
    model,
    messages: buildMessagesFromDraft(draft),
    maxTokens,
    temperature,
    stream: draft.stream,
  };

  if (draft.credentialMode === "rawKey") {
    return {
      ...base,
      rawApiKey: draft.rawApiKey.trim(),
    };
  }

  return {
    ...base,
    virtualKeyId: draft.virtualKeyId.trim(),
  };
}

export function resolveModelOptionList(
  availableModels: readonly AvailableModelDto[],
  selectedModel: string,
): AvailableModelDto[] {
  const trimmed = selectedModel.trim();
  if (!trimmed || availableModels.some((m) => m.modelId === trimmed)) {
    return [...availableModels];
  }
  // L2 筛选滞留/自定义模型保护：当前选定模型不在预设列表中时临时保留在顶部
  return [
    {
      modelId: trimmed,
      displayName: `${trimmed}（自定义映射）`,
      inputNanoPer1m: 0,
      cachedInputNanoPer1m: null,
      outputNanoPer1m: 0,
    },
    ...availableModels,
  ];
}

/* ---------- 零内联 HTML 拼接的结构化语法分词器 ---------- */

export interface BuildCodeTokensParams {
  baseUrl: string;
  draft: PlaygroundDraft;
  /** 当选择已有子 Key 时传入该 Key 的脱敏掩码；若为 rawKey 模式则自动对 draft.rawApiKey 脱敏。 */
  keyMask: string | null;
}

/**
 * 将 JSON 字符串字面量转义并安全嵌入 POSIX 单引号 `'...'` 参数中（单引号转为 `'\''` 防命令注入）。
 */
function toShellSingleQuotedJsonStr(raw: string): string {
  return JSON.stringify(raw).replace(/'/g, "'\\''");
}

function escapeDoubleQuotedShell(raw: string): string {
  return raw.replace(/\\/g, "\\\\").replace(/"/g, '\\"').replace(/\$/g, "\\$").replace(/`/g, "\\`");
}

function toPythonStringLiteral(raw: string): string {
  const escaped = raw
    .replace(/\\/g, "\\\\")
    .replace(/"/g, '\\"')
    .replace(/\r/g, "\\r")
    .replace(/\n/g, "\\n")
    .replace(/\t/g, "\\t");
  return `"${escaped}"`;
}

function formatNumberLiteral(val: number, fallback: number): string {
  return Number.isFinite(val) ? String(val) : String(fallback);
}

export function buildCurlTokens({ baseUrl, draft, keyMask }: BuildCodeTokensParams): CodeToken[] {
  const cleanBase = baseUrl.replace(/\/+$/, "");
  const endpoint = `${cleanBase}/chat/completions`;
  const effectiveMask =
    draft.credentialMode === "rawKey"
      ? maskApiKeyForPreview(draft.rawApiKey)
      : maskApiKeyForPreview(keyMask);
  const model = draft.model.trim() || "gpt-6.2-sol";
  const messages = buildMessagesFromDraft(draft);
  const maxTokensLit = formatNumberLiteral(draft.maxTokens, DEFAULT_MAX_TOKENS);
  const temperatureLit = formatNumberLiteral(draft.temperature, DEFAULT_TEMPERATURE);

  const tokens: CodeToken[] = [
    { kind: "kw", text: "curl" },
    { kind: "plain", text: " " },
    { kind: "flag", text: draft.stream ? "-N -X POST" : "-X POST" },
    { kind: "plain", text: " " },
    { kind: "str", text: `"${escapeDoubleQuotedShell(endpoint)}"` },
    { kind: "plain", text: " \\\n  " },
    { kind: "flag", text: "-H" },
    { kind: "plain", text: " " },
    { kind: "str", text: '"Content-Type: application/json"' },
    { kind: "plain", text: " \\\n  " },
    { kind: "flag", text: "-H" },
    { kind: "plain", text: " " },
    { kind: "str", text: `"Authorization: Bearer ${escapeDoubleQuotedShell(effectiveMask)}"` },
    { kind: "plain", text: " \\\n  " },
    { kind: "flag", text: "-d" },
    { kind: "plain", text: " '{\n    " },
    { kind: "key", text: '"model"' },
    { kind: "plain", text: ": " },
    { kind: "str", text: toShellSingleQuotedJsonStr(model) },
    { kind: "plain", text: ",\n    " },
    { kind: "key", text: '"messages"' },
    { kind: "plain", text: ": [\n" },
  ];

  messages.forEach((msg, index) => {
    const isLast = index === messages.length - 1;
    tokens.push(
      { kind: "plain", text: "      { " },
      { kind: "key", text: '"role"' },
      { kind: "plain", text: ": " },
      { kind: "str", text: toShellSingleQuotedJsonStr(msg.role) },
      { kind: "plain", text: ", " },
      { kind: "key", text: '"content"' },
      { kind: "plain", text: ": " },
      { kind: "str", text: toShellSingleQuotedJsonStr(msg.content) },
      { kind: "plain", text: isLast ? " }\n" : " },\n" },
    );
  });

  tokens.push(
    { kind: "plain", text: "    ],\n    " },
    { kind: "key", text: '"max_tokens"' },
    { kind: "plain", text: ": " },
    { kind: "kw", text: maxTokensLit },
    { kind: "plain", text: ",\n    " },
    { kind: "key", text: '"temperature"' },
    { kind: "plain", text: ": " },
    { kind: "kw", text: temperatureLit },
    { kind: "plain", text: ",\n    " },
    { kind: "key", text: '"stream"' },
    { kind: "plain", text: ": " },
    { kind: "kw", text: draft.stream ? "true" : "false" },
    { kind: "plain", text: "\n  }'" },
  );

  return tokens;
}

export function buildPythonSdkTokens({
  baseUrl,
  draft,
  keyMask,
}: BuildCodeTokensParams): CodeToken[] {
  const cleanBase = baseUrl.replace(/\/+$/, "");
  const effectiveMask =
    draft.credentialMode === "rawKey"
      ? maskApiKeyForPreview(draft.rawApiKey)
      : maskApiKeyForPreview(keyMask);
  const model = draft.model.trim() || "gpt-6.2-sol";
  const messages = buildMessagesFromDraft(draft);
  const maxTokensLit = formatNumberLiteral(draft.maxTokens, DEFAULT_MAX_TOKENS);
  const temperatureLit = formatNumberLiteral(draft.temperature, DEFAULT_TEMPERATURE);

  const tokens: CodeToken[] = [
    { kind: "kw", text: "from" },
    { kind: "plain", text: " openai " },
    { kind: "kw", text: "import" },
    { kind: "plain", text: " OpenAI\n\nclient = OpenAI(\n    " },
    { kind: "flag", text: "base_url" },
    { kind: "plain", text: "=" },
    { kind: "str", text: toPythonStringLiteral(cleanBase) },
    { kind: "plain", text: ",\n    " },
    { kind: "flag", text: "api_key" },
    { kind: "plain", text: "=" },
    { kind: "str", text: toPythonStringLiteral(effectiveMask) },
    { kind: "plain", text: ",\n)\n\nresponse = client.chat.completions.create(\n    " },
    { kind: "flag", text: "model" },
    { kind: "plain", text: "=" },
    { kind: "str", text: toPythonStringLiteral(model) },
    { kind: "plain", text: ",\n    " },
    { kind: "flag", text: "messages" },
    { kind: "plain", text: "=[\n" },
  ];

  for (const msg of messages) {
    tokens.push(
      { kind: "plain", text: "        {" },
      { kind: "key", text: '"role"' },
      { kind: "plain", text: ": " },
      { kind: "str", text: toPythonStringLiteral(msg.role) },
      { kind: "plain", text: ", " },
      { kind: "key", text: '"content"' },
      { kind: "plain", text: ": " },
      { kind: "str", text: toPythonStringLiteral(msg.content) },
      { kind: "plain", text: "},\n" },
    );
  }

  tokens.push(
    { kind: "plain", text: "    ],\n    " },
    { kind: "flag", text: "max_tokens" },
    { kind: "plain", text: "=" },
    { kind: "kw", text: maxTokensLit },
    { kind: "plain", text: ",\n    " },
    { kind: "flag", text: "temperature" },
    { kind: "plain", text: "=" },
    { kind: "kw", text: temperatureLit },
    { kind: "plain", text: ",\n    " },
    { kind: "flag", text: "stream" },
    { kind: "plain", text: "=" },
    { kind: "kw", text: draft.stream ? "True" : "False" },
    { kind: "plain", text: ",\n)\n\n" },
  );

  if (draft.stream) {
    tokens.push(
      { kind: "kw", text: "for" },
      { kind: "plain", text: " chunk " },
      { kind: "kw", text: "in" },
      { kind: "plain", text: " response:\n    delta = chunk.choices[0].delta.content\n    " },
      { kind: "kw", text: "if" },
      { kind: "plain", text: " delta:\n        print(delta, " },
      { kind: "flag", text: "end" },
      { kind: "plain", text: "=" },
      { kind: "str", text: '""' },
      { kind: "plain", text: ", " },
      { kind: "flag", text: "flush" },
      { kind: "plain", text: "=" },
      { kind: "kw", text: "True" },
      { kind: "plain", text: ")" },
    );
  } else {
    tokens.push({ kind: "plain", text: "print(response.choices[0].message.content)" });
  }

  return tokens;
}

function normalizeAnthropicOrigin(baseUrl: string): string {
  return baseUrl.replace(/\/+$/, "").replace(/\/v1$/i, "");
}

export function buildClaudeCurlTokens({
  baseUrl,
  draft,
  keyMask,
}: BuildCodeTokensParams): CodeToken[] {
  const cleanOrigin = normalizeAnthropicOrigin(baseUrl);
  const endpoint = `${cleanOrigin}/v1/messages`;
  const effectiveMask =
    draft.credentialMode === "rawKey"
      ? maskApiKeyForPreview(draft.rawApiKey)
      : maskApiKeyForPreview(keyMask);
  const model = draft.model.trim() || "claude-opus-5-5";
  const systemPrompt = draft.systemPrompt.trim();
  const userContent = draft.userPrompt.trim() || DEFAULT_USER_PROMPT;
  const maxTokensLit = formatNumberLiteral(draft.maxTokens, DEFAULT_MAX_TOKENS);
  const temperatureLit = formatNumberLiteral(draft.temperature, DEFAULT_TEMPERATURE);

  const tokens: CodeToken[] = [
    { kind: "kw", text: "curl" },
    { kind: "plain", text: " " },
    { kind: "flag", text: draft.stream ? "-N -X POST" : "-X POST" },
    { kind: "plain", text: " " },
    { kind: "str", text: `"${escapeDoubleQuotedShell(endpoint)}"` },
    { kind: "plain", text: " \\\n  " },
    { kind: "flag", text: "-H" },
    { kind: "plain", text: " " },
    { kind: "str", text: '"Content-Type: application/json"' },
    { kind: "plain", text: " \\\n  " },
    { kind: "flag", text: "-H" },
    { kind: "plain", text: " " },
    { kind: "str", text: `"x-api-key: ${escapeDoubleQuotedShell(effectiveMask)}"` },
    { kind: "plain", text: " \\\n  " },
    { kind: "flag", text: "-H" },
    { kind: "plain", text: " " },
    { kind: "str", text: '"anthropic-version: 2023-06-01"' },
    { kind: "plain", text: " \\\n  " },
    { kind: "flag", text: "-d" },
    { kind: "plain", text: " '{\n    " },
    { kind: "key", text: '"model"' },
    { kind: "plain", text: ": " },
    { kind: "str", text: toShellSingleQuotedJsonStr(model) },
    { kind: "plain", text: ",\n    " },
    { kind: "key", text: '"max_tokens"' },
    { kind: "plain", text: ": " },
    { kind: "kw", text: maxTokensLit },
    { kind: "plain", text: ",\n    " },
    { kind: "key", text: '"temperature"' },
    { kind: "plain", text: ": " },
    { kind: "kw", text: temperatureLit },
    { kind: "plain", text: ",\n    " },
    { kind: "key", text: '"stream"' },
    { kind: "plain", text: ": " },
    { kind: "kw", text: draft.stream ? "true" : "false" },
  ];

  if (systemPrompt.length > 0) {
    tokens.push(
      { kind: "plain", text: ",\n    " },
      { kind: "key", text: '"system"' },
      { kind: "plain", text: ": " },
      { kind: "str", text: toShellSingleQuotedJsonStr(systemPrompt) },
    );
  }

  tokens.push(
    { kind: "plain", text: ",\n    " },
    { kind: "key", text: '"messages"' },
    { kind: "plain", text: ": [\n      { " },
    { kind: "key", text: '"role"' },
    { kind: "plain", text: ": " },
    { kind: "str", text: '"user"' },
    { kind: "plain", text: ", " },
    { kind: "key", text: '"content"' },
    { kind: "plain", text: ": " },
    { kind: "str", text: toShellSingleQuotedJsonStr(userContent) },
    { kind: "plain", text: " }\n    ]\n  }'" },
  );

  return tokens;
}

export function buildAnthropicSdkTokens({
  baseUrl,
  draft,
  keyMask,
}: BuildCodeTokensParams): CodeToken[] {
  const cleanOrigin = normalizeAnthropicOrigin(baseUrl);
  const effectiveMask =
    draft.credentialMode === "rawKey"
      ? maskApiKeyForPreview(draft.rawApiKey)
      : maskApiKeyForPreview(keyMask);
  const model = draft.model.trim() || "claude-opus-5-5";
  const systemPrompt = draft.systemPrompt.trim();
  const userContent = draft.userPrompt.trim() || DEFAULT_USER_PROMPT;
  const maxTokensLit = formatNumberLiteral(draft.maxTokens, DEFAULT_MAX_TOKENS);
  const temperatureLit = formatNumberLiteral(draft.temperature, DEFAULT_TEMPERATURE);

  const tokens: CodeToken[] = [
    { kind: "kw", text: "from" },
    { kind: "plain", text: " anthropic " },
    { kind: "kw", text: "import" },
    { kind: "plain", text: " Anthropic\n\nclient = Anthropic(\n    " },
    { kind: "flag", text: "base_url" },
    { kind: "plain", text: "=" },
    { kind: "str", text: toPythonStringLiteral(cleanOrigin) },
    { kind: "plain", text: ",\n    " },
    { kind: "flag", text: "api_key" },
    { kind: "plain", text: "=" },
    { kind: "str", text: toPythonStringLiteral(effectiveMask) },
    { kind: "plain", text: ",\n)\n\n" },
  ];

  const indent = draft.stream ? "    " : "";
  if (draft.stream) {
    tokens.push(
      { kind: "kw", text: "with" },
      { kind: "plain", text: " client.messages.stream(\n" },
    );
  } else {
    tokens.push({ kind: "plain", text: "message = client.messages.create(\n" });
  }

  tokens.push(
    { kind: "plain", text: `${indent}    ` },
    { kind: "flag", text: "model" },
    { kind: "plain", text: "=" },
    { kind: "str", text: toPythonStringLiteral(model) },
    { kind: "plain", text: `,\n${indent}    ` },
    { kind: "flag", text: "max_tokens" },
    { kind: "plain", text: "=" },
    { kind: "kw", text: maxTokensLit },
    { kind: "plain", text: `,\n${indent}    ` },
    { kind: "flag", text: "temperature" },
    { kind: "plain", text: "=" },
    { kind: "kw", text: temperatureLit },
    { kind: "plain", text: ",\n" },
  );

  if (systemPrompt.length > 0) {
    tokens.push(
      { kind: "plain", text: `${indent}    ` },
      { kind: "flag", text: "system" },
      { kind: "plain", text: "=" },
      { kind: "str", text: toPythonStringLiteral(systemPrompt) },
      { kind: "plain", text: ",\n" },
    );
  }

  tokens.push(
    { kind: "plain", text: `${indent}    ` },
    { kind: "flag", text: "messages" },
    { kind: "plain", text: `=[\n${indent}        {` },
    { kind: "key", text: '"role"' },
    { kind: "plain", text: ": " },
    { kind: "str", text: '"user"' },
    { kind: "plain", text: ", " },
    { kind: "key", text: '"content"' },
    { kind: "plain", text: ": " },
    { kind: "str", text: toPythonStringLiteral(userContent) },
    { kind: "plain", text: `},\n${indent}    ],\n` },
  );

  if (draft.stream) {
    tokens.push(
      { kind: "plain", text: ") " },
      { kind: "kw", text: "as" },
      { kind: "plain", text: " stream:\n    " },
      { kind: "kw", text: "for" },
      { kind: "plain", text: " text " },
      { kind: "kw", text: "in" },
      { kind: "plain", text: " stream.text_stream:\n        print(text, " },
      { kind: "flag", text: "end" },
      { kind: "plain", text: "=" },
      { kind: "str", text: '""' },
      { kind: "plain", text: ", " },
      { kind: "flag", text: "flush" },
      { kind: "plain", text: "=" },
      { kind: "kw", text: "True" },
      { kind: "plain", text: ")" },
    );
  } else {
    tokens.push({ kind: "plain", text: ")\n\nprint(message.content[0].text)" });
  }

  return tokens;
}

export function tokensToPlainText(tokens: readonly CodeToken[]): string {
  return tokens.map((t) => t.text).join("");
}

export function countUnicodeChars(text: string): number {
  let count = 0;
  for (const _ch of text) {
    count += 1;
  }
  return count;
}
