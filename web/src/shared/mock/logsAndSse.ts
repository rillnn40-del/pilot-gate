/**
 * 键集游标日志、Playground 流式调试与管理端 1Hz 实时监控 SSE Mock 路由（Slice 6：logs & observability SSE）。
 */

import { ceilTokenCostNanoUsd } from "../format.ts";
import type {
  ListLogsResponse,
  LiveEventDto,
  LiveMetaEvent,
  LiveTickEvent,
  LiveTrafficBucketDto,
  PlaygroundDeltaEvent,
  PlaygroundDoneEvent,
  PlaygroundErrorEvent,
  PlaygroundMetaEvent,
  PlaygroundRequest,
  UsageLogDto,
} from "../types.ts";
import {
  type AuthenticatedContext,
  jsonResponse,
  type MockHttpResponse,
  type MockStore,
  parseJsonBody,
} from "./state.ts";

export function buildLiveTickFrame(store: MockStore): string {
  const now = store.getNow();
  const sec = Math.floor(now / 1000);
  const date = new Date(sec * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  const bucket: LiveTrafficBucketDto = {
    secondEpoch: sec,
    label: `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`,
    requests: 3 + (sec % 7),
    errors: sec % 11 === 0 ? 1 : 0,
    tokens: 640 + (sec % 9) * 180,
  };
  const payload: LiveTickEvent = {
    serverNowMs: now,
    bucket,
  };
  return `event: tick\ndata: ${JSON.stringify(payload)}\n\n`;
}

export function handleLogsAndSseRoutes(
  store: MockStore,
  ctx: AuthenticatedContext,
): MockHttpResponse | null {
  const { method, subPath, urlObj, body, user, scenario, now } = ctx;

  if (subPath === "/logs" && method === "GET") {
    const scope = urlObj.searchParams.get("scope") ?? "mine";
    if (scope === "all" && user.role !== "admin") {
      return store.errorResponse(403, "FORBIDDEN", "仅管理员可查看全局日志");
    }

    if (scenario === "empty" || scenario === "filtered-empty") {
      const emptyRes: ListLogsResponse = { serverNowMs: now, items: [], nextCursor: null };
      return jsonResponse(200, emptyRes);
    }

    const rawLimit = Number.parseInt(urlObj.searchParams.get("limit") ?? "50", 10);
    const limit = Math.min(100, Math.max(1, Number.isFinite(rawLimit) ? rawLimit : 50));
    const q = (urlObj.searchParams.get("q") ?? "").trim().toLowerCase();
    const statusFilter = urlObj.searchParams.get("status") ?? "all";
    const modelFilter = (urlObj.searchParams.get("model") ?? "").trim();
    const cursor = urlObj.searchParams.get("cursor");

    let pool = [...store.usageLogs];
    if (scenario === "dense") {
      const extraLogs: UsageLogDto[] = Array.from({ length: 80 }, (_, idx) => ({
        id: `ulg_dense_${String(80 - idx).padStart(4, "0")}`,
        requestId: `req_dense_${String(80 - idx).padStart(4, "0")}`,
        userId: user.id,
        virtualKeyId: "vk_prod_main",
        virtualKeyMask: "sk-pilot-7f...9c1d",
        channelId: "ch_openai_primary",
        channelName: "OpenAI US-East 主力池",
        model: idx % 2 === 0 ? "gpt-4o-mini" : "claude-3-7-sonnet",
        isStream: true,
        statusCode: idx % 15 === 0 ? 502 : 200,
        errorCode: idx % 15 === 0 ? "UPSTREAM_ERROR" : null,
        promptTokens: 480 + idx * 12,
        cachedTokens: idx % 3 === 0 ? 160 : 0,
        completionTokens: 920 + idx * 19,
        isEstimatedUsage: false,
        costNanoUsd: 640_000 + idx * 15_000,
        ttftMs: 140 + (idx % 10) * 19,
        durationMs: 1120 + (idx % 9) * 210,
        failoverAttempts: idx % 11 === 0 ? 1 : 0,
        createdAtMs: now - (idx + 25) * 30_000,
      }));
      pool = [...pool, ...extraLogs];
    }

    pool.sort((a, b) =>
      b.createdAtMs !== a.createdAtMs ? b.createdAtMs - a.createdAtMs : b.id.localeCompare(a.id),
    );

    let filtered = pool.filter((item) => (scope === "all" ? true : item.userId === user.id));
    if (statusFilter === "ok") {
      filtered = filtered.filter((item) => item.statusCode >= 200 && item.statusCode < 400);
    }
    if (statusFilter === "error") {
      filtered = filtered.filter((item) => item.statusCode >= 400);
    }
    if (modelFilter) filtered = filtered.filter((item) => item.model === modelFilter);
    if (q) {
      filtered = filtered.filter(
        (item) =>
          item.model.toLowerCase().includes(q) ||
          item.virtualKeyMask.toLowerCase().includes(q) ||
          item.requestId.toLowerCase().includes(q),
      );
    }

    if (cursor) {
      const sepIdx = cursor.indexOf(":");
      if (sepIdx > 0) {
        const curTs = Number.parseInt(cursor.slice(0, sepIdx), 10);
        const curId = cursor.slice(sepIdx + 1);
        if (Number.isFinite(curTs)) {
          filtered = filtered.filter(
            (item) =>
              item.createdAtMs < curTs ||
              (item.createdAtMs === curTs && item.id.localeCompare(curId) < 0),
          );
        }
      }
    }

    const slice = filtered.slice(0, limit);
    const hasMore = filtered.length > limit;
    const lastItem = slice[slice.length - 1];
    const nextCursor = hasMore && lastItem ? `${lastItem.createdAtMs}:${lastItem.id}` : null;

    const res: ListLogsResponse = {
      serverNowMs: now,
      items: slice,
      nextCursor,
    };
    return jsonResponse(200, res);
  }

  if (subPath === "/playground/completions" && method === "POST") {
    const payload = parseJsonBody<PlaygroundRequest>(body);
    if (!payload || !payload.model || !Array.isArray(payload.messages) || payload.messages.length === 0) {
      return store.errorResponse(400, "VALIDATION_FAILED", "请选择模型并输入至少一条消息");
    }

    const rawCandidate = payload.rawApiKey?.trim();
    const matchedKey = payload.virtualKeyId
      ? store.virtualKeys.find((k) => k.id === payload.virtualKeyId && k.userId === user.id)
      : rawCandidate
        ? store.virtualKeys.find((k) => k.rawKey === rawCandidate)
        : store.virtualKeys.find((k) => k.userId === user.id && k.enabled);

    if (!matchedKey || !matchedKey.enabled) {
      return store.errorResponse(400, "VALIDATION_FAILED", "未找到可用的虚拟子 Key");
    }

    const sseHeaders: Record<string, string> = {
      "content-type": "text/event-stream; charset=utf-8",
      "cache-control": "no-cache, no-transform",
      "x-accel-buffering": "no",
      "x-content-type-options": "nosniff",
    };

    if (scenario === "degraded" && payload.model === "rate-limit-429") {
      const errEvt: PlaygroundErrorEvent = {
        code: "RATE_LIMITED",
        message: "子 Key 触发每分钟请求速率上限",
        status: 429,
        retryAfterSec: 12,
      };
      const frames = [`: ping\n\n`, `event: error\ndata: ${JSON.stringify(errEvt)}\n\n`];
      return { status: 200, headers: sseHeaders, body: frames.join(""), isSse: true, sseFrames: frames };
    }

    const pricing = store.pricings.find((p) => p.modelId === payload.model) ?? store.pricings[0];
    const promptText = payload.messages.map((m) => m.content).join(" ");
    const promptTokens = Math.max(8, Math.ceil(promptText.length / 3));
    const chunks = [
      "Pilot Gate ",
      "已通过单写池外流式通道 ",
      `（模型 ${payload.model}）`,
      "完成响应，",
      "并按纳美元向上取整原子结算。",
    ];
    const completionTokens = 28;
    const cachedTokens =
      pricing?.cachedInputNanoPer1m !== null &&
      pricing?.cachedInputNanoPer1m !== undefined &&
      promptTokens >= 12
        ? Math.floor(promptTokens / 2)
        : 0;
    const uncachedTokens = promptTokens - cachedTokens;
    const standardInRate = pricing?.inputNanoPer1m ?? 150_000_000;
    const cachedInRate = pricing?.cachedInputNanoPer1m ?? standardInRate;
    const uncachedCost = ceilTokenCostNanoUsd(uncachedTokens, standardInRate);
    const cachedCost = ceilTokenCostNanoUsd(cachedTokens, cachedInRate);
    const outCost = ceilTokenCostNanoUsd(completionTokens, pricing?.outputNanoPer1m ?? 600_000_000);
    const costNanoUsd = Number(uncachedCost + cachedCost + outCost);

    user.balanceNanoUsd -= costNanoUsd;
    matchedKey.quotaUsedNanoUsd += costNanoUsd;
    matchedKey.lastUsedAtMs = now;

    const reqId = store.nextId("req");
    store.usageLogs.unshift({
      id: store.nextId("ulg"),
      requestId: reqId,
      userId: user.id,
      virtualKeyId: matchedKey.id,
      virtualKeyMask: matchedKey.keyMask,
      channelId: "ch_mock_local",
      channelName: "Mock 确定性流仿真器",
      model: payload.model,
      isStream: true,
      statusCode: 200,
      errorCode: null,
      promptTokens,
      cachedTokens,
      completionTokens,
      isEstimatedUsage: false,
      costNanoUsd,
      ttftMs: 94,
      durationMs: 420,
      failoverAttempts: 0,
      createdAtMs: now,
    });

    const metaEvt: PlaygroundMetaEvent = {
      requestId: reqId,
      serverNowMs: now,
      model: payload.model,
      keyMask: matchedKey.keyMask,
    };
    const doneEvt: PlaygroundDoneEvent = {
      ttftMs: 94,
      durationMs: 420,
      promptTokens,
      cachedTokens,
      completionTokens,
      isEstimatedUsage: false,
      costNanoUsd,
      tps: 66.7,
      balanceAfterNanoUsd: user.balanceNanoUsd,
    };

    const frames: string[] = [
      `: ping\n\n`,
      `event: meta\ndata: ${JSON.stringify(metaEvt)}\n\n`,
      ...chunks.map((c) => {
        const delta: PlaygroundDeltaEvent = { content: c };
        return `event: delta\ndata: ${JSON.stringify(delta)}\n\n`;
      }),
      `event: done\ndata: ${JSON.stringify(doneEvt)}\n\n`,
    ];

    return {
      status: 200,
      headers: sseHeaders,
      body: frames.join(""),
      isSse: true,
      sseFrames: frames,
    };
  }

  if (subPath === "/admin/live/sse" && method === "GET") {
    const baseSec = Math.floor(now / 1000);
    const pad = (n: number) => String(n).padStart(2, "0");
    const buckets: LiveTrafficBucketDto[] = Array.from({ length: 30 }, (_, idx) => {
      const sec = baseSec - (29 - idx);
      const d = new Date(sec * 1000);
      const isEmpty = scenario === "empty";
      return {
        secondEpoch: sec,
        label: `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`,
        requests: isEmpty ? 0 : (sec + idx) % 9,
        errors: isEmpty ? 0 : scenario === "degraded" && idx % 5 === 0 ? 2 : 0,
        tokens: isEmpty ? 0 : ((sec + idx) % 9) * 210,
      };
    });

    const recentEvents: LiveEventDto[] =
      scenario === "empty"
        ? []
        : store.usageLogs.slice(0, 20).map((l) => ({
            id: l.id,
            requestId: l.requestId,
            model: l.model,
            virtualKeyMask: l.virtualKeyMask,
            channelName: l.channelName,
            statusCode: l.statusCode,
            durationMs: l.durationMs,
            costNanoUsd: l.costNanoUsd,
            createdAtMs: l.createdAtMs,
          }));

    const metaEvt: LiveMetaEvent = {
      serverNowMs: now,
      buckets,
      recentEvents,
    };

    const frames = [
      `: ping\n\n`,
      `event: meta\ndata: ${JSON.stringify(metaEvt)}\n\n`,
      buildLiveTickFrame(store),
    ];

    return {
      status: 200,
      headers: {
        "content-type": "text/event-stream; charset=utf-8",
        "cache-control": "no-cache, no-transform",
        "x-accel-buffering": "no",
        "x-content-type-options": "nosniff",
      },
      body: frames.join(""),
      isSse: true,
      sseFrames: frames,
    };
  }

  return null;
}
