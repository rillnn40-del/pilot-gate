import { useCallback, useEffect, useRef, useState } from "react";

import { getApiBaseUrl, triggerSessionExpired } from "@/shared/api";
import { recordServerNowMs } from "@/shared/format";
import type { LiveTrafficBucketDto } from "@/shared/types";

import {
  appendToLiveRingBuffer,
  computeReconnectDelayMs,
  consumeLiveSseBuffer,
  type DecodedLiveMessage,
  decodeLiveSseFrame,
  LIVE_RING_BUFFER_CAPACITY,
  LIVE_WATCHDOG_TIMEOUT_MS,
  type LiveConnectionStatus,
  type LiveStreamEntry,
  mergeLiveBuckets,
} from "./liveModel";

export interface LiveStreamState {
  status: LiveConnectionStatus;
  errorMessage: string | null;
  buckets: LiveTrafficBucketDto[];
  entries: LiveStreamEntry[];
  lastFlushEpoch: number;
  lastDroppedCount: number;
  lastAppendedCount: number;
  lastServerNowMs: number | null;
  receivedFramesCount: number;
  isPaused: boolean;
}

export interface UseLiveTrafficStreamResult extends LiveStreamState {
  togglePause: () => void;
  reconnectNow: () => void;
  clearBuffer: () => void;
}

const INITIAL_STATE: LiveStreamState = {
  status: "connecting",
  errorMessage: null,
  buckets: [],
  entries: [],
  lastFlushEpoch: 0,
  lastDroppedCount: 0,
  lastAppendedCount: 0,
  lastServerNowMs: null,
  receivedFramesCount: 0,
  isPaused: false,
};

/**
 * 管理端受控 SSE 实时监控钩子（L1 第 3.2 节硬契约）：
 * - 连接 `${getApiBaseUrl()}/admin/live/sse` 流式解码 `meta | tick | request | done` 与 `: ping` 注释帧；
 * - 维护 `2.5 × 15000ms = 37500ms` 看门狗，收到任意帧立即重置，超时自动退避重连；
 * - `document.hidden` 后台标签页暂停重连循环，回到前台立即 `0ms` 恢复；
 * - `requestAnimationFrame` 单帧合并提交至 30s 桶与 2,000 行单调唯一键环形缓冲。
 */
export function useLiveTrafficStream(enabled: boolean): UseLiveTrafficStreamResult {
  const [state, setState] = useState<LiveStreamState>(INITIAL_STATE);
  const [manualNonce, setManualNonce] = useState(0);

  const isPausedRef = useRef(false);
  const nextSeqRef = useRef(1);
  const flushEpochRef = useRef(0);
  const pendingQueueRef = useRef<DecodedLiveMessage[]>([]);
  const rafIdRef = useRef<number>(0);
  const watchdogIdRef = useRef<number | null>(null);
  const reconnectTimerIdRef = useRef<number | null>(null);
  const reconnectAttemptRef = useRef(0);
  const waitingForVisibleRef = useRef(false);
  const activeAbortRef = useRef<AbortController | null>(null);
  const connIdRef = useRef(0);

  const flushPendingQueue = useCallback(() => {
    rafIdRef.current = 0;
    const batch = pendingQueueRef.current;
    if (batch.length === 0) {
      return;
    }
    pendingQueueRef.current = [];

    let latestServerNow: number | null = null;
    for (const msg of batch) {
      if (msg.type === "meta" || msg.type === "tick") {
        latestServerNow = msg.payload.serverNowMs;
      } else if (msg.type === "request" && typeof msg.payload.serverNowMs === "number") {
        latestServerNow = msg.payload.serverNowMs;
      }
    }
    if (latestServerNow !== null) {
      recordServerNowMs(latestServerNow);
    }

    setState((prev) => {
      let nextBuckets = prev.buckets;
      let nextEntries = prev.entries;
      let totalDropped = 0;
      let totalAppended = 0;

      for (const msg of batch) {
        if (msg.type === "meta") {
          if (msg.payload.buckets.length > 0) {
            nextBuckets = mergeLiveBuckets(nextBuckets, msg.payload.buckets);
          }
          if (msg.payload.recentEvents.length > 0) {
            const ringRes = appendToLiveRingBuffer({
              current: nextEntries,
              incoming: msg.payload.recentEvents,
              nextSeq: nextSeqRef.current,
              capacity: LIVE_RING_BUFFER_CAPACITY,
              sortIncomingChronological: true,
            });
            nextEntries = ringRes.entries;
            nextSeqRef.current = ringRes.nextSeq;
            totalDropped += ringRes.droppedCount;
            totalAppended += ringRes.appendedCount;
          }
        } else if (msg.type === "tick") {
          nextBuckets = mergeLiveBuckets(nextBuckets, msg.payload.bucket);
          if (msg.payload.latestEvent) {
            const ringRes = appendToLiveRingBuffer({
              current: nextEntries,
              incoming: [msg.payload.latestEvent],
              nextSeq: nextSeqRef.current,
              capacity: LIVE_RING_BUFFER_CAPACITY,
            });
            nextEntries = ringRes.entries;
            nextSeqRef.current = ringRes.nextSeq;
            totalDropped += ringRes.droppedCount;
            totalAppended += ringRes.appendedCount;
          }
        } else if (msg.type === "request") {
          if (msg.payload.bucket) {
            nextBuckets = mergeLiveBuckets(nextBuckets, msg.payload.bucket);
          }
          const ringRes = appendToLiveRingBuffer({
            current: nextEntries,
            incoming: [msg.payload.event],
            nextSeq: nextSeqRef.current,
            capacity: LIVE_RING_BUFFER_CAPACITY,
          });
          nextEntries = ringRes.entries;
          nextSeqRef.current = ringRes.nextSeq;
          totalDropped += ringRes.droppedCount;
          totalAppended += ringRes.appendedCount;
        }
      }

      flushEpochRef.current += 1;

      return {
        ...prev,
        buckets: nextBuckets,
        entries: nextEntries,
        lastFlushEpoch: flushEpochRef.current,
        lastDroppedCount: totalDropped,
        lastAppendedCount: totalAppended,
        lastServerNowMs: latestServerNow ?? prev.lastServerNowMs,
        receivedFramesCount: prev.receivedFramesCount + batch.length,
      };
    });
  }, []);

  const enqueueDecodedMessage = useCallback(
    (msg: DecodedLiveMessage) => {
      pendingQueueRef.current.push(msg);
      if (typeof document !== "undefined" && document.hidden) {
        // 后台标签页 rAF 被浏览器节流时避免堆积超过 64 帧，低频直接合批落盘
        if (pendingQueueRef.current.length >= 32) {
          if (rafIdRef.current) {
            window.cancelAnimationFrame(rafIdRef.current);
            rafIdRef.current = 0;
          }
          flushPendingQueue();
        }
        return;
      }
      if (!rafIdRef.current) {
        rafIdRef.current = window.requestAnimationFrame(flushPendingQueue);
      }
    },
    [flushPendingQueue],
  );

  useEffect(() => {
    if (!enabled) {
      return;
    }

    let disposed = false;

    const clearWatchdog = () => {
      if (watchdogIdRef.current !== null) {
        window.clearTimeout(watchdogIdRef.current);
        watchdogIdRef.current = null;
      }
    };

    const clearReconnectTimer = () => {
      if (reconnectTimerIdRef.current !== null) {
        window.clearTimeout(reconnectTimerIdRef.current);
        reconnectTimerIdRef.current = null;
      }
    };

    const scheduleReconnect = (reasonMessage: string) => {
      if (disposed || isPausedRef.current) return;
      clearWatchdog();
      clearReconnectTimer();

      setState((prev) => ({
        ...prev,
        status: "reconnecting",
        errorMessage: reasonMessage,
      }));

      if (typeof document !== "undefined" && document.hidden) {
        // 后台标签页暂停重连循环，待 visibilitychange 回到前台立即恢复
        waitingForVisibleRef.current = true;
        return;
      }

      const delayMs = computeReconnectDelayMs(reconnectAttemptRef.current);
      reconnectAttemptRef.current += 1;
      reconnectTimerIdRef.current = window.setTimeout(() => {
        reconnectTimerIdRef.current = null;
        if (!disposed && !isPausedRef.current) {
          void connectStream();
        }
      }, delayMs);
    };

    const connectStream = async () => {
      if (disposed || isPausedRef.current) return;
      if (typeof document !== "undefined" && document.hidden) {
        waitingForVisibleRef.current = true;
        setState((prev) => ({ ...prev, status: "reconnecting" }));
        return;
      }

      waitingForVisibleRef.current = false;
      clearWatchdog();
      clearReconnectTimer();
      activeAbortRef.current?.abort();

      const connId = connIdRef.current + 1;
      connIdRef.current = connId;
      const controller = new AbortController();
      activeAbortRef.current = controller;

      const armWatchdog = () => {
        clearWatchdog();
        watchdogIdRef.current = window.setTimeout(() => {
          if (disposed || connId !== connIdRef.current || isPausedRef.current) return;
          controller.abort();
          scheduleReconnect("超过 37.5 秒未收到实时心跳，正在自动重连…");
        }, LIVE_WATCHDOG_TIMEOUT_MS);
      };

      setState((prev) => ({
        ...prev,
        status: reconnectAttemptRef.current > 0 ? "reconnecting" : "connecting",
        errorMessage: null,
      }));

      armWatchdog();

      try {
        const response = await fetch(`${getApiBaseUrl()}/admin/live/sse`, {
          method: "GET",
          credentials: "same-origin",
          cache: "no-store",
          headers: {
            accept: "text/event-stream",
          },
          signal: controller.signal,
        });

        if (disposed || connId !== connIdRef.current) return;
        armWatchdog();

        if (!response.ok) {
          clearWatchdog();
          if (response.status === 401) {
            setState((prev) => ({
              ...prev,
              status: "error",
              errorMessage: "会话认证已失效，正在同步登录状态…",
            }));
            triggerSessionExpired();
            return;
          }
          if (response.status === 403) {
            setState((prev) => ({
              ...prev,
              status: "error",
              errorMessage: "当前账号无实时流量监控权限 (403 FORBIDDEN)",
            }));
            return;
          }
          scheduleReconnect(`实时流握手返回异常状态 (${response.status})，正在退避重连…`);
          return;
        }

        if (!response.body) {
          scheduleReconnect("当前环境未返回可读事件流，正在重试…");
          return;
        }

        reconnectAttemptRef.current = 0;
        setState((prev) => ({
          ...prev,
          status: "live",
          errorMessage: null,
        }));

        const reader = response.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        let closedExplicitly = false;

        while (!disposed && connId === connIdRef.current && !isPausedRef.current) {
          const { value, done } = await reader.read();
          if (done) {
            break;
          }
          armWatchdog();

          const chunkText = decoder.decode(value, { stream: true });
          if (chunkText.length === 0) continue;

          buffer += chunkText;
          const parsed = consumeLiveSseBuffer(buffer);
          buffer = parsed.rest;

          for (const rawFrame of parsed.frames) {
            armWatchdog();
            const decoded = decodeLiveSseFrame(rawFrame);
            if (!decoded) continue;

            if (decoded.type === "heartbeat") {
              setState((prev) => ({
                ...prev,
                receivedFramesCount: prev.receivedFramesCount + 1,
              }));
              continue;
            }

            if (decoded.type === "done") {
              closedExplicitly = true;
              clearWatchdog();
              if (rafIdRef.current) {
                window.cancelAnimationFrame(rafIdRef.current);
                rafIdRef.current = 0;
              }
              flushPendingQueue();
              setState((prev) => ({
                ...prev,
                status: "closed",
                errorMessage: "网关服务正在平滑停机排空，实时流已正常闭合。",
              }));
              await reader.cancel().catch(() => {});
              break;
            }

            enqueueDecodedMessage(decoded);
          }

          if (closedExplicitly) {
            return;
          }
        }

        if (!disposed && connId === connIdRef.current && !isPausedRef.current && !closedExplicitly) {
          scheduleReconnect("实时连接已中断，正在自动重连…");
        }
      } catch (err) {
        if (disposed || connId !== connIdRef.current || isPausedRef.current) {
          return;
        }
        if (err && typeof err === "object" && "name" in err && err.name === "AbortError") {
          return;
        }
        scheduleReconnect("实时流网络不可达，正在退避重连…");
      }
    };

    const handleVisibilityChange = () => {
      if (disposed || isPausedRef.current) return;
      if (document.hidden) {
        if (reconnectTimerIdRef.current !== null) {
          clearReconnectTimer();
          waitingForVisibleRef.current = true;
        }
        return;
      }
      if (pendingQueueRef.current.length > 0 && !rafIdRef.current) {
        rafIdRef.current = window.requestAnimationFrame(flushPendingQueue);
      }
      if (waitingForVisibleRef.current || reconnectTimerIdRef.current !== null) {
        clearReconnectTimer();
        waitingForVisibleRef.current = false;
        reconnectAttemptRef.current = 0;
        void connectStream();
      }
    };

    document.addEventListener("visibilitychange", handleVisibilityChange);

    if (!isPausedRef.current) {
      void connectStream();
    }

    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", handleVisibilityChange);
      clearWatchdog();
      clearReconnectTimer();
      if (rafIdRef.current) {
        window.cancelAnimationFrame(rafIdRef.current);
        rafIdRef.current = 0;
      }
      activeAbortRef.current?.abort();
      activeAbortRef.current = null;
    };
  }, [enabled, enqueueDecodedMessage, flushPendingQueue, manualNonce]);

  const togglePause = useCallback(() => {
    const nextPaused = !isPausedRef.current;
    isPausedRef.current = nextPaused;

    if (nextPaused) {
      connIdRef.current += 1;
      activeAbortRef.current?.abort();
      activeAbortRef.current = null;
      if (watchdogIdRef.current !== null) {
        window.clearTimeout(watchdogIdRef.current);
        watchdogIdRef.current = null;
      }
      if (reconnectTimerIdRef.current !== null) {
        window.clearTimeout(reconnectTimerIdRef.current);
        reconnectTimerIdRef.current = null;
      }
      if (rafIdRef.current) {
        window.cancelAnimationFrame(rafIdRef.current);
        rafIdRef.current = 0;
      }
      flushPendingQueue();
      setState((prev) => ({
        ...prev,
        isPaused: true,
        status: "paused",
        errorMessage: null,
      }));
    } else {
      reconnectAttemptRef.current = 0;
      setState((prev) => ({
        ...prev,
        isPaused: false,
        status: "connecting",
        errorMessage: null,
      }));
      setManualNonce((n) => n + 1);
    }
  }, [flushPendingQueue]);

  const reconnectNow = useCallback(() => {
    isPausedRef.current = false;
    reconnectAttemptRef.current = 0;
    setState((prev) => ({
      ...prev,
      isPaused: false,
      status: "connecting",
      errorMessage: null,
    }));
    setManualNonce((n) => n + 1);
  }, []);

  const clearBuffer = useCallback(() => {
    setState((prev) => ({
      ...prev,
      entries: [],
      lastDroppedCount: 0,
      lastAppendedCount: 0,
    }));
  }, []);

  return {
    ...state,
    togglePause,
    reconnectNow,
    clearBuffer,
  };
}
