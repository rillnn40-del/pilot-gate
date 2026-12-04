/**
 * Playground 受控 SSE 流式客户端与跨页草稿保活仓库：
 * - fetch POST {API_BASE}/playground/completions（同源 Cookie + X-CSRF-Token）
 * - 高频 delta 内存队列 + requestAnimationFrame 每帧最多合并提交 1 次状态更新
 * - 主动停止或登出收场调用 AbortController.abort()，静默捕获 AbortError 平滑转 stopped（0 未捕获异常、0 错误 Toast）
 * - 流正常 done 后自动失效 bootstrap / walletOverview / ["logs"] / keys 共享缓存
 * - 参数草稿与上次输出在同账号切页返回时保留，切换用户或退出登录时自动中止并清空（防明文密钥残留）
 */

import { type QueryClient, queryOptions, useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useSyncExternalStore } from "react";

import {
  apiRequest,
  getApiBaseUrl,
  getSessionCsrfToken,
  registerSessionClearedListener,
  triggerSessionExpired,
} from "../../shared/api";
import { recordServerNowMs } from "../../shared/format";
import { type PollIntervalSec, toRefetchInterval } from "../../shared/polling";
import { queryKeys, shouldRetryQuery } from "../../shared/queryKeys";
import type {
  ApiErrorCode,
  ApiErrorEnvelope,
  ListKeysResponse,
  PlaygroundDeltaEvent,
  PlaygroundRequest,
  VirtualKeyDto,
} from "../../shared/types";

import {
  type CodeSnippetLang,
  createDefaultPlaygroundDraft,
  createInitialRunState,
  createSseFrameParser,
  decodePlaygroundSseFrame,
  type PlaygroundDraft,
  type PlaygroundRunAction,
  type PlaygroundRunState,
  type RawSseItem,
  transitionRunState,
} from "./playgroundModel";

const SSE_WATCHDOG_MS = 37_500; // 2.5 × 15s 心跳看门狗（对齐 docs/contracts.md 第 5 节）
const STORE_CHANGE_EVENT = "pilot-playground-store";
const TOGGLE_KEY_MUTATION_KEY = ["keys", "toggle"] as const;

export interface PlaygroundSessionSnapshot {
  ownerUserId: string | null;
  draft: PlaygroundDraft;
  codeLang: CodeSnippetLang;
  runState: PlaygroundRunState;
}

let sessionSnapshot: PlaygroundSessionSnapshot = {
  ownerUserId: null,
  draft: createDefaultPlaygroundDraft(),
  codeLang: "curl",
  runState: createInitialRunState(),
};

interface ActiveStreamHandle {
  controller: AbortController;
  reason: "user_stop" | "teardown" | "superseded" | null;
}

let activeStream: ActiveStreamHandle | null = null;
const subscribers = new Set<() => void>();

function notifyStoreSubscribers(): void {
  for (const listener of subscribers) {
    listener();
  }
  if (typeof window !== "undefined") {
    window.dispatchEvent(new Event(STORE_CHANGE_EVENT));
  }
}

function subscribePlaygroundStore(onStoreChange: () => void): () => void {
  subscribers.add(onStoreChange);
  return () => {
    subscribers.delete(onStoreChange);
  };
}

export function getPlaygroundSnapshot(): PlaygroundSessionSnapshot {
  return sessionSnapshot;
}

export function dispatchPlaygroundRunAction(action: PlaygroundRunAction): void {
  const nextRun = transitionRunState(sessionSnapshot.runState, action);
  if (nextRun === sessionSnapshot.runState) return;
  sessionSnapshot = {
    ...sessionSnapshot,
    runState: nextRun,
  };
  notifyStoreSubscribers();
}

export function updatePlaygroundDraft(
  updater: Partial<PlaygroundDraft> | ((prev: PlaygroundDraft) => PlaygroundDraft),
): void {
  const nextDraft =
    typeof updater === "function" ? updater(sessionSnapshot.draft) : { ...sessionSnapshot.draft, ...updater };
  sessionSnapshot = {
    ...sessionSnapshot,
    draft: nextDraft,
  };
  notifyStoreSubscribers();
}

export function setPlaygroundCodeLang(lang: CodeSnippetLang): void {
  if (sessionSnapshot.codeLang === lang) return;
  sessionSnapshot = {
    ...sessionSnapshot,
    codeLang: lang,
  };
  notifyStoreSubscribers();
}

/**
 * 用户主动点击「停止生成」：标记 user_stop 后调用 abort()，保留已收到的正文并静默切为 stopped。
 */
export function stopActivePlaygroundStream(): void {
  if (activeStream) {
    activeStream.reason = "user_stop";
    activeStream.controller.abort();
  }
  dispatchPlaygroundRunAction({ type: "STOP" });
}

/**
 * 登出、会话失效或切换登录用户时集中收场：静默中止在途流并彻底擦除内存草稿（含粘贴的 rawApiKey）。
 */
export function teardownPlaygroundSession(nextOwnerUserId: string | null = null): void {
  if (activeStream) {
    activeStream.reason = "teardown";
    activeStream.controller.abort();
    activeStream = null;
  }
  sessionSnapshot = {
    ownerUserId: nextOwnerUserId,
    draft: createDefaultPlaygroundDraft(),
    codeLang: "curl",
    runState: createInitialRunState(),
  };
  notifyStoreSubscribers();
}

registerSessionClearedListener(() => {
  teardownPlaygroundSession(null);
});

export function ensurePlaygroundOwner(userId: string | null | undefined): void {
  const normalized = userId ?? null;
  if (normalized === null) return;
  if (sessionSnapshot.ownerUserId === null) {
    sessionSnapshot = {
      ...sessionSnapshot,
      ownerUserId: normalized,
    };
    notifyStoreSubscribers();
    return;
  }
  if (sessionSnapshot.ownerUserId !== normalized) {
    teardownPlaygroundSession(normalized);
  }
}

/* ---------- 底层流式执行器（支持依赖注入以便确定性 Vitest 单元测试） ---------- */

export interface ExecutePlaygroundStreamOptions {
  request: PlaygroundRequest;
  keyMask: string | null;
  dispatch?: (action: PlaygroundRunAction) => void;
  onDoneInvalidate?: () => void;
  onSessionExpired?: () => void;
  fetchImpl?: typeof fetch;
  scheduleFrame?: (cb: () => void) => number;
  cancelFrame?: (id: number) => void;
  watchdogMs?: number;
  nowMs?: () => number;
}

function defaultScheduleFrame(cb: () => void): number {
  if (typeof requestAnimationFrame === "function") {
    return requestAnimationFrame(() => cb());
  }
  return setTimeout(cb, 16) as unknown as number;
}

function defaultCancelFrame(id: number): void {
  if (typeof cancelAnimationFrame === "function") {
    cancelAnimationFrame(id);
    return;
  }
  clearTimeout(id);
}

export function isAbortError(err: unknown): boolean {
  if (!err || typeof err !== "object") return false;
  if ("name" in err && (err as { name?: unknown }).name === "AbortError") {
    return true;
  }
  return false;
}

export async function executePlaygroundStream(
  options: ExecutePlaygroundStreamOptions,
): Promise<void> {
  const dispatch = options.dispatch ?? dispatchPlaygroundRunAction;
  const fetchFn = options.fetchImpl ?? fetch;
  const scheduleFrame = options.scheduleFrame ?? defaultScheduleFrame;
  const cancelFrame = options.cancelFrame ?? defaultCancelFrame;
  const watchdogMs = options.watchdogMs ?? SSE_WATCHDOG_MS;
  const getNow = options.nowMs ?? (() => Date.now());

  // 若仍有上一轮未结束的流，标记为 superseded 并静默中止，防止旧流异步尾包污染新流
  if (activeStream) {
    activeStream.reason = "superseded";
    activeStream.controller.abort();
    activeStream = null;
  }

  const controller = new AbortController();
  const handle: ActiveStreamHandle = {
    controller,
    reason: null,
  };
  activeStream = handle;

  const isCurrent = () =>
    activeStream === handle && handle.reason !== "teardown" && handle.reason !== "superseded";

  dispatch({
    type: "START",
    model: options.request.model,
    keyMask: options.keyMask,
    nowMs: getNow(),
  });

  let deltaQueue: PlaygroundDeltaEvent[] = [];
  let rafId: number | null = null;
  let watchdogTimer: ReturnType<typeof setTimeout> | null = null;
  let watchdogTimedOut = false;
  let streamEstablished = false;

  const clearWatchdog = () => {
    if (watchdogTimer !== null) {
      clearTimeout(watchdogTimer);
      watchdogTimer = null;
    }
  };

  const resetWatchdog = () => {
    clearWatchdog();
    watchdogTimer = setTimeout(() => {
      watchdogTimedOut = true;
      controller.abort();
    }, watchdogMs);
  };

  const flushDeltaQueueSync = () => {
    if (rafId !== null) {
      cancelFrame(rafId);
      rafId = null;
    }
    if (deltaQueue.length === 0) return;
    const batch = deltaQueue;
    deltaQueue = [];
    if (isCurrent()) {
      dispatch({ type: "DELTA_BATCH", batch });
    }
  };

  const enqueueDelta = (delta: PlaygroundDeltaEvent) => {
    if (!isCurrent()) return;
    deltaQueue.push(delta);
    if (rafId === null) {
      rafId = scheduleFrame(() => {
        rafId = null;
        if (deltaQueue.length === 0) return;
        const batch = deltaQueue;
        deltaQueue = [];
        if (isCurrent()) {
          dispatch({ type: "DELTA_BATCH", batch });
        }
      });
    }
  };

  const processRawItems = (items: readonly RawSseItem[]) => {
    for (const rawItem of items) {
      if (!isCurrent()) return;
      const decoded = decodePlaygroundSseFrame(rawItem);
      switch (decoded.type) {
        case "comment":
          // `: ping` 心跳仅刷新看门狗，不触发 React 重渲染
          break;
        case "meta":
          if (decoded.payload.serverNowMs > 0) {
            recordServerNowMs(decoded.payload.serverNowMs);
          }
          dispatch({ type: "META", payload: decoded.payload });
          break;
        case "delta":
          enqueueDelta(decoded.payload);
          break;
        case "done":
          flushDeltaQueueSync();
          dispatch({ type: "DONE", payload: decoded.payload });
          options.onDoneInvalidate?.();
          break;
        case "error":
          flushDeltaQueueSync();
          if (decoded.payload.status === 401 || decoded.payload.code === "SESSION_EXPIRED") {
            triggerSessionExpired();
            options.onSessionExpired?.();
            return;
          }
          dispatch({
            type: "ERROR",
            error: {
              code: decoded.payload.code,
              message: decoded.payload.message,
              status: decoded.payload.status,
              retryAfterSec: decoded.payload.retryAfterSec,
            },
          });
          break;
        case "parse_error":
          flushDeltaQueueSync();
          dispatch({
            type: "ERROR",
            error: {
              code: "PARSE_ERROR",
              message: `解析流式事件帧（${decoded.event}）失败，响应格式不合法。`,
            },
          });
          break;
        case "unknown":
          break;
      }
    }
  };

  try {
    const headers: Record<string, string> = {
      "content-type": "application/json",
      accept: "text/event-stream, application/json",
    };
    const csrfToken = getSessionCsrfToken();
    if (csrfToken) {
      headers["x-csrf-token"] = csrfToken;
    }

    resetWatchdog();

    const response = await fetchFn(`${getApiBaseUrl()}/playground/completions`, {
      method: "POST",
      credentials: "same-origin",
      headers,
      body: JSON.stringify(options.request),
      signal: controller.signal,
    });

    if (!isCurrent()) {
      clearWatchdog();
      return;
    }

    resetWatchdog();

    if (!response.ok) {
      clearWatchdog();
      const rawText = await response.text();
      if (!isCurrent()) {
        return;
      }
      let parsed: unknown = null;
      if (rawText.length > 0) {
        try {
          parsed = JSON.parse(rawText) as unknown;
        } catch {
          parsed = null;
        }
      }

      if (parsed && typeof parsed === "object" && "serverNowMs" in parsed) {
        const srvNow = (parsed as { serverNowMs?: unknown }).serverNowMs;
        if (typeof srvNow === "number") {
          recordServerNowMs(srvNow);
        }
      }

      const retryHeader = response.headers.get("retry-after");
      const retryParsed = retryHeader ? Number.parseInt(retryHeader, 10) : Number.NaN;
      const retryAfterSec = Number.isFinite(retryParsed) && retryParsed > 0 ? retryParsed : undefined;

      let code: ApiErrorCode = response.status === 401 ? "SESSION_EXPIRED" : "INTERNAL_ERROR";
      let message = `请求失败 (HTTP ${response.status})`;
      let requestId: string | undefined;

      if (parsed && typeof parsed === "object" && "error" in parsed) {
        const env = parsed as ApiErrorEnvelope;
        code = env.error.code;
        message = env.error.message;
        requestId = env.error.requestId;
      }

      if (response.status === 401 && code === "SESSION_EXPIRED") {
        triggerSessionExpired();
        options.onSessionExpired?.();
        return;
      }

      dispatch({
        type: "ERROR",
        error: {
          code,
          message,
          status: response.status,
          ...(retryAfterSec !== undefined ? { retryAfterSec } : {}),
          ...(requestId ? { requestId } : {}),
        },
      });
      return;
    }

    streamEstablished = true;
    const parser = createSseFrameParser();

    if (!response.body) {
      const fullText = await response.text();
      clearWatchdog();
      if (!isCurrent()) {
        return;
      }
      processRawItems(parser.feed(fullText));
      parser.flush();
      flushDeltaQueueSync();
      if (isCurrent() && handle.reason !== "user_stop") {
        dispatch({ type: "STREAM_CLOSED" });
      }
      return;
    }

    const reader = response.body.getReader();
    const decoder = new TextDecoder("utf-8");

    while (true) {
      const { done, value } = await reader.read();
      if (!isCurrent()) {
        void reader.cancel().catch(() => {});
        break;
      }
      resetWatchdog();
      if (done) {
        const tail = decoder.decode();
        if (tail.length > 0) {
          processRawItems(parser.feed(tail));
        }
        parser.flush();
        break;
      }
      if (value) {
        const chunkText = decoder.decode(value, { stream: true });
        if (chunkText.length > 0) {
          processRawItems(parser.feed(chunkText));
        }
      }
    }

    clearWatchdog();
    flushDeltaQueueSync();

    if (isCurrent() && handle.reason !== "user_stop") {
      dispatch({ type: "STREAM_CLOSED" });
    }
  } catch (err) {
    clearWatchdog();

    if (!isCurrent()) {
      if (rafId !== null) {
        cancelFrame(rafId);
        rafId = null;
      }
      deltaQueue = [];
      return;
    }

    flushDeltaQueueSync();

    if (watchdogTimedOut) {
      dispatch({
        type: "STREAM_CLOSED",
        reason: "流式通道超过 37.5 秒未收到任何增量或心跳帧，连接已异常中断。",
      });
      return;
    }

    if (handle.reason === "user_stop" || controller.signal.aborted || isAbortError(err)) {
      dispatch({ type: "STOP" });
      return;
    }

    if (streamEstablished) {
      dispatch({
        type: "STREAM_CLOSED",
        reason: "底层网络连接在流式传输中途断开，已完整保留已接收内容。",
      });
      return;
    }

    dispatch({
      type: "ERROR",
      error: {
        code: "UPSTREAM_ERROR",
        message: "网络连接失败，暂时无法发起流式调试请求。",
      },
    });
  } finally {
    clearWatchdog();
    if (rafId !== null) {
      cancelFrame(rafId);
      rafId = null;
    }
    if (activeStream === handle) {
      activeStream = null;
    }
  }
}

export function invalidateAfterPlaygroundDone(queryClient: QueryClient): void {
  void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
  void queryClient.invalidateQueries({ queryKey: queryKeys.walletOverview });
  void queryClient.invalidateQueries({ queryKey: ["logs"] });
  void queryClient.invalidateQueries({ queryKey: queryKeys.keys });
}

/* ---------- 共享子密钥缓存查询（对齐 L1 防冲回乐观更新保护，零跨 features 私有引用） ---------- */

function reconcileCachedKeys(
  fresh: ListKeysResponse,
  queryClient: QueryClient,
): ListKeysResponse {
  const cached = queryClient.getQueryData<ListKeysResponse>(queryKeys.keys);
  if (!cached) return fresh;

  const pendingToggles = queryClient.getMutationCache().findAll({
    mutationKey: TOGGLE_KEY_MUTATION_KEY,
    status: "pending",
  });
  const mutatingIds = new Set<string>();
  for (const m of pendingToggles) {
    const vars = m.state.variables as { id?: string } | undefined;
    if (vars?.id) mutatingIds.add(vars.id);
  }

  const prevMap = new Map<string, VirtualKeyDto>(cached.keys.map((k) => [k.id, k]));
  return {
    serverNowMs: fresh.serverNowMs,
    keys: fresh.keys.map((item) => {
      const prev = prevMap.get(item.id);
      if (!prev) return item;
      if (mutatingIds.has(item.id)) return { ...item, enabled: prev.enabled };
      if (prev.version > item.version) return prev;
      return item;
    }),
  };
}

export function usePlaygroundKeysQuery(pollSec: PollIntervalSec) {
  const queryClient = useQueryClient();
  return useQuery(
    queryOptions({
      queryKey: queryKeys.keys,
      queryFn: async ({ signal }) => {
        const fresh = await apiRequest<ListKeysResponse>("/keys", { signal });
        return reconcileCachedKeys(fresh, queryClient);
      },
      refetchInterval: toRefetchInterval(pollSec),
      refetchIntervalInBackground: false,
      refetchOnWindowFocus: false,
      retry: shouldRetryQuery,
    }),
  );
}

/* ---------- React 视图绑定钩子 ---------- */

export function usePlaygroundSession(userId: string | undefined) {
  const queryClient = useQueryClient();

  useEffect(() => {
    ensurePlaygroundOwner(userId);
  }, [userId]);

  // 当页面因退出登录或 401 SESSION_EXPIRED 被卸载（csrfToken 已置空）时，立即静默中止在途流并擦除草稿
  useEffect(() => {
    return () => {
      if (getSessionCsrfToken() === null) {
        teardownPlaygroundSession(null);
      }
    };
  }, []);

  const snapshot = useSyncExternalStore(
    subscribePlaygroundStore,
    getPlaygroundSnapshot,
    getPlaygroundSnapshot,
  );

  // 渲染期同步隔离：若上一位用户在其他页面退出后切换了新账号，首帧渲染亦绝不暴露前任草稿
  const isForeignOwner =
    Boolean(userId) &&
    snapshot.ownerUserId !== null &&
    snapshot.ownerUserId !== userId;

  const safeDraft = isForeignOwner ? createDefaultPlaygroundDraft() : snapshot.draft;
  const safeCodeLang: CodeSnippetLang = isForeignOwner ? "curl" : snapshot.codeLang;
  const safeRunState = isForeignOwner ? createInitialRunState() : snapshot.runState;

  const startStream = useCallback(
    async (request: PlaygroundRequest, keyMask: string | null) => {
      await executePlaygroundStream({
        request,
        keyMask,
        onDoneInvalidate: () => invalidateAfterPlaygroundDone(queryClient),
        onSessionExpired: () => {
          teardownPlaygroundSession(null);
          void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
        },
      });
    },
    [queryClient],
  );

  const stopStream = useCallback(() => {
    stopActivePlaygroundStream();
  }, []);

  const resetOutput = useCallback(() => {
    dispatchPlaygroundRunAction({ type: "RESET" });
  }, []);

  return {
    draft: safeDraft,
    codeLang: safeCodeLang,
    runState: safeRunState,
    updateDraft: updatePlaygroundDraft,
    setCodeLang: setPlaygroundCodeLang,
    startStream,
    stopStream,
    resetOutput,
  };
}
