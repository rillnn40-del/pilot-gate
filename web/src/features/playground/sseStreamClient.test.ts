import { describe, expect, it, vi } from "vitest";

import { logoutSession, setSessionCsrfToken } from "../../shared/api";

import { createDefaultPlaygroundDraft, type PlaygroundRunAction } from "./playgroundModel";
import {
  ensurePlaygroundOwner,
  executePlaygroundStream,
  getPlaygroundSnapshot,
  stopActivePlaygroundStream,
  teardownPlaygroundSession,
  updatePlaygroundDraft,
} from "./sseStreamClient";

function encodeChunks(chunks: readonly string[]): ReadableStream<Uint8Array> {
  const encoder = new TextEncoder();
  let idx = 0;
  return new ReadableStream<Uint8Array>({
    pull(controller) {
      const next = chunks[idx];
      idx += 1;
      if (next === undefined) {
        controller.close();
        return;
      }
      controller.enqueue(encoder.encode(next));
    },
  });
}

describe("sseStreamClient — rAF 合帧背压、零 AbortError 停止与异常断流集成验证", () => {
  it("同帧内到达的多条高频 delta 合并为单次 DELTA_BATCH 提交，收到 done 后触发缓存失效", async () => {
    teardownPlaygroundSession("usr_admin");
    setSessionCsrfToken("csrf_test_01");

    const rafCallbacks: Array<() => void> = [];
    const actions: PlaygroundRunAction[] = [];
    let invalidated = 0;
    let capturedHeaders: Record<string, string> = {};

    const stream = encodeChunks([
      ': ping\n\nevent: meta\ndata: {"requestId":"req_raf","serverNowMs":1765000000100,"model":"gpt-4o-mini","keyMask":"sk-pilot-7f...9c1d"}\n\n',
      'event: delta\ndata: {"content":"第一块、"}\n\nevent: delta\ndata: {"content":"第二块、"}\n\nevent: delta\ndata: {"content":"第三块。"}\n\n',
      'event: done\ndata: {"ttftMs":80,"durationMs":300,"promptTokens":10,"completionTokens":15,"isEstimatedUsage":false,"costNanoUsd":12000,"tps":50.0,"balanceAfterNanoUsd":900000}\n\n',
    ]);

    const fetchMock: typeof fetch = vi.fn(async (_input, init) => {
      capturedHeaders = (init?.headers ?? {}) as Record<string, string>;
      return new Response(stream, {
        status: 200,
        headers: { "content-type": "text/event-stream; charset=utf-8" },
      });
    });

    await executePlaygroundStream({
      request: {
        virtualKeyId: "vk_prod_main",
        model: "gpt-4o-mini",
        messages: [{ role: "user", content: "hi" }],
        stream: true,
      },
      keyMask: "sk-pilot-7f...9c1d",
      fetchImpl: fetchMock,
      scheduleFrame: (cb) => {
        rafCallbacks.push(cb);
        return rafCallbacks.length;
      },
      cancelFrame: () => {},
      dispatch: (act) => {
        actions.push(act);
      },
      onDoneInvalidate: () => {
        invalidated += 1;
      },
    });

    // 验证自动注入 X-CSRF-Token
    expect(capturedHeaders["x-csrf-token"]).toBe("csrf_test_01");

    // 3 条连续 delta 仅合并产生 1 次 DELTA_BATCH，且排在 DONE 之前
    const deltaActions = actions.filter((a) => a.type === "DELTA_BATCH");
    expect(deltaActions).toHaveLength(1);
    expect(deltaActions[0]).toEqual({
      type: "DELTA_BATCH",
      batch: [
        { content: "第一块、" },
        { content: "第二块、" },
        { content: "第三块。" },
      ],
    });
    expect(actions.some((a) => a.type === "DONE")).toBe(true);
    expect(invalidated).toBe(1);
  });

  it("底层流未发 done 提前闭合时，严格判定为 interrupted 并保留已收到的正文", async () => {
    teardownPlaygroundSession("usr_admin");

    const truncatedStream = encodeChunks([
      'event: meta\ndata: {"requestId":"req_drop","serverNowMs":1765000000200,"model":"gpt-4o","keyMask":"sk-pilot-7f...9c1d"}\n\n',
      'event: delta\ndata: {"content":"断流前已收到的正文"}\n\n',
    ]);

    await executePlaygroundStream({
      request: {
        virtualKeyId: "vk_prod_main",
        model: "gpt-4o",
        messages: [{ role: "user", content: "test drop" }],
      },
      keyMask: "sk-pilot-7f...9c1d",
      fetchImpl: async () =>
        new Response(truncatedStream, {
          status: 200,
          headers: { "content-type": "text/event-stream" },
        }),
    });

    const snap = getPlaygroundSnapshot().runState;
    expect(snap.phase).toBe("interrupted");
    expect(snap.content).toBe("断流前已收到的正文");
    expect(snap.error?.code).toBe("STREAM_INTERRUPTED");
  });

  it("用户点击停止时调用 AbortController.abort()，静默捕获 AbortError 转为 stopped 且保留正文", async () => {
    teardownPlaygroundSession("usr_admin");

    const encoder = new TextEncoder();
    const controllableStream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(
          encoder.encode('event: delta\ndata: {"content":"停止前保留的句子"}\n\n'),
        );
      },
      pull() {
        // 挂起等待用户主动调用 stopActivePlaygroundStream()
        return new Promise<void>(() => {});
      },
    });

    const fetchMock: typeof fetch = (_input, init) => {
      const signal = init?.signal;
      return Promise.resolve(
        new Response(
          new ReadableStream<Uint8Array>({
            async start(ctrl) {
              const reader = controllableStream.getReader();
              signal?.addEventListener("abort", () => {
                const abortErr = new DOMException("The operation was aborted.", "AbortError");
                ctrl.error(abortErr);
                void reader.cancel();
              });
              const first = await reader.read();
              if (first.value) ctrl.enqueue(first.value);
            },
          }),
          { status: 200, headers: { "content-type": "text/event-stream" } },
        ),
      );
    };

    const runPromise = executePlaygroundStream({
      request: {
        virtualKeyId: "vk_prod_main",
        model: "gpt-4o-mini",
        messages: [{ role: "user", content: "stop test" }],
      },
      keyMask: "sk-pilot-7f...9c1d",
      fetchImpl: fetchMock,
    });

    // 等首包入队后触发主动停止
    await new Promise((r) => setTimeout(r, 25));
    stopActivePlaygroundStream();
    await expect(runPromise).resolves.toBeUndefined();

    const snap = getPlaygroundSnapshot().runState;
    expect(snap.phase).toBe("stopped");
    expect(snap.content).toBe("停止前保留的句子");
    expect(snap.error).toBeNull();
  });

  it("HTTP 429 响应自动提取 Retry-After 退避秒数；切换登录账号时彻底清空前任草稿与明文 Key", async () => {
    teardownPlaygroundSession("usr_admin");
    updatePlaygroundDraft({
      credentialMode: "rawKey",
      rawApiKey: "sk-pilot-secret9999999999",
      userPrompt: "Admin private prompt",
    });

    await executePlaygroundStream({
      request: {
        rawApiKey: "sk-pilot-secret9999999999",
        model: "gpt-4o-mini",
        messages: [{ role: "user", content: "Admin private prompt" }],
      },
      keyMask: "sk-pilot-secr...9999",
      fetchImpl: async () =>
        new Response(
          JSON.stringify({
            error: {
              code: "RATE_LIMITED",
              message: "请求过于频繁",
              requestId: "req_429",
            },
            serverNowMs: 1765000000500,
          }),
          {
            status: 429,
            headers: {
              "content-type": "application/json",
              "retry-after": "15",
            },
          },
        ),
    });

    expect(getPlaygroundSnapshot().runState.phase).toBe("error");
    expect(getPlaygroundSnapshot().runState.error).toMatchObject({
      code: "RATE_LIMITED",
      status: 429,
      retryAfterSec: 15,
      requestId: "req_429",
    });

    // 同用户再次确认草稿仍在
    ensurePlaygroundOwner("usr_admin");
    expect(getPlaygroundSnapshot().draft.userPrompt).toBe("Admin private prompt");

    // 切换为 usr_alice 时彻底重置草稿与粘贴的 rawApiKey
    ensurePlaygroundOwner("usr_alice");
    expect(getPlaygroundSnapshot().ownerUserId).toBe("usr_alice");
    expect(getPlaygroundSnapshot().draft.rawApiKey).toBe("");
    expect(getPlaygroundSnapshot().runState.phase).toBe("idle");
  });

  it("B5: 跨页（Playground 未挂载）执行 logoutSession 时立即中止在途流并擦除 rawApiKey 与草稿", async () => {
    teardownPlaygroundSession("usr_admin");
    setSessionCsrfToken("csrf_cross_page");
    updatePlaygroundDraft({
      credentialMode: "rawKey",
      rawApiKey: "sk-pilot-cross-page-secret",
      userPrompt: "Sensitive prompt left before switching to /overview",
    });

    let capturedStreamSignal: AbortSignal | undefined;
    const hangingStreamPromise = executePlaygroundStream({
      request: {
        rawApiKey: "sk-pilot-cross-page-secret",
        model: "gpt-4o-mini",
        messages: [{ role: "user", content: "Streaming in background" }],
      },
      keyMask: "sk-pilot-cros...cret",
      fetchImpl: (_input, init) => {
        capturedStreamSignal = init?.signal ?? undefined;
        return new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () => {
            reject(new DOMException("Aborted", "AbortError"));
          });
        });
      },
    });

    await new Promise((r) => setTimeout(r, 10));
    expect(getPlaygroundSnapshot().runState.phase).toBe("connecting");

    const fetchSpy = vi
      .spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(new Response(null, { status: 204 }));
    await logoutSession();
    fetchSpy.mockRestore();

    await expect(hangingStreamPromise).resolves.toBeUndefined();
    expect(capturedStreamSignal?.aborted).toBe(true);
    expect(getPlaygroundSnapshot().ownerUserId).toBeNull();
    expect(getPlaygroundSnapshot().draft.rawApiKey).toBe("");
    expect(getPlaygroundSnapshot().draft.userPrompt).toBe(
      createDefaultPlaygroundDraft().userPrompt,
    );
    expect(getPlaygroundSnapshot().runState.phase).toBe("idle");
  });

  it("B5: 旧流被新流覆盖（supersede）或停止后重启时，旧流迟到的 AbortError 与 rAF 绝不污染新流状态", async () => {
    teardownPlaygroundSession("usr_admin");

    const pendingRafA: Array<() => void> = [];
    const streamACtrl: { rejectRead: ((reason?: unknown) => void) | null } = { rejectRead: null };
    const encoder = new TextEncoder();

    // 启动流 A：吐出一块 delta 入队 rAF（暂不触发 rAF），随后在第二次 read() 处挂起等待延迟 reject
    let streamAReadCalls = 0;
    const streamAResponse = new Response(
      new ReadableStream<Uint8Array>({
        pull(ctrl) {
          streamAReadCalls += 1;
          if (streamAReadCalls === 1) {
            ctrl.enqueue(encoder.encode('event: delta\ndata: {"content":"旧流A残留、"}\n\n'));
            return Promise.resolve();
          }
          return new Promise<void>((_resolve, reject) => {
            streamACtrl.rejectRead = reject;
          });
        },
      }),
      { status: 200, headers: { "content-type": "text/event-stream" } },
    );

    const runAPromise = executePlaygroundStream({
      request: {
        virtualKeyId: "vk_1",
        model: "gpt-4o-mini",
        messages: [{ role: "user", content: "Stream A" }],
      },
      keyMask: "sk-pilot-1111...1111",
      fetchImpl: async () => streamAResponse,
      scheduleFrame: (cb) => {
        pendingRafA.push(cb);
        return pendingRafA.length;
      },
      cancelFrame: () => {},
    });

    await new Promise((r) => setTimeout(r, 15));

    // 紧接着直接启动新流 B（覆盖流 A），流 B 持续保持打开处于 streaming 态
    const streamBCtrl: { finish: (() => void) | null } = { finish: null };
    let streamBReadCalls = 0;
    const streamBResponse = new Response(
      new ReadableStream<Uint8Array>({
        pull(ctrl) {
          streamBReadCalls += 1;
          if (streamBReadCalls === 1) {
            ctrl.enqueue(
              encoder.encode(
                'event: meta\ndata: {"requestId":"req_b","serverNowMs":1765000000900,"model":"gpt-4o","keyMask":"sk-pilot-2222...2222"}\n\nevent: delta\ndata: {"content":"新流B正常吐字"}\n\n',
              ),
            );
            return Promise.resolve();
          }
          return new Promise<void>((resolve) => {
            streamBCtrl.finish = () => {
              ctrl.enqueue(
                encoder.encode(
                  'event: done\ndata: {"ttftMs":50,"durationMs":120,"promptTokens":8,"completionTokens":6,"isEstimatedUsage":false,"costNanoUsd":5000,"tps":50.0,"balanceAfterNanoUsd":995000}\n\n',
                ),
              );
              ctrl.close();
              resolve();
            };
          });
        },
      }),
      { status: 200, headers: { "content-type": "text/event-stream" } },
    );

    const runBPromise = executePlaygroundStream({
      request: {
        virtualKeyId: "vk_2",
        model: "gpt-4o",
        messages: [{ role: "user", content: "Stream B" }],
      },
      keyMask: "sk-pilot-2222...2222",
      fetchImpl: async () => streamBResponse,
      scheduleFrame: (cb) => {
        cb();
        return 1;
      },
      cancelFrame: () => {},
    });

    await new Promise((r) => setTimeout(r, 15));
    expect(getPlaygroundSnapshot().runState.phase).toBe("streaming");
    expect(getPlaygroundSnapshot().runState.content).toBe("新流B正常吐字");

    // 此时让流 A 迟到的 rAF 和延迟的 AbortError 依次触发！
    for (const staleCb of pendingRafA) {
      staleCb();
    }
    streamACtrl.rejectRead?.(new DOMException("Stale stream A aborted", "AbortError"));
    await expect(runAPromise).resolves.toBeUndefined();

    // 断言流 B 绝未被流 A 的 STOP 或旧增量篡改！
    expect(getPlaygroundSnapshot().runState.phase).toBe("streaming");
    expect(getPlaygroundSnapshot().runState.content).toBe("新流B正常吐字");

    streamBCtrl.finish?.();
    await expect(runBPromise).resolves.toBeUndefined();
    expect(getPlaygroundSnapshot().runState.phase).toBe("ok");
    expect(getPlaygroundSnapshot().runState.content).toBe("新流B正常吐字");
  });
});
