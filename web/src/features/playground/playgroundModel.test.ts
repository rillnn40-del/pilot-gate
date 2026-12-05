import { describe, expect, it } from "vitest";

import type { AvailableModelDto, VirtualKeyDto } from "../../shared/types";

import {
  buildAnthropicSdkTokens,
  buildClaudeCurlTokens,
  buildCurlTokens,
  buildMetadataCapsules,
  buildPlaygroundRequest,
  buildPythonSdkTokens,
  createInitialRunState,
  createSseFrameParser,
  decodePlaygroundSseFrame,
  getPhaseBadgeMeta,
  maskApiKeyForPreview,
  resolveUsableVirtualKeys,
  tokensToPlainText,
  transitionRunState,
  validatePlaygroundDraft,
  type PlaygroundDraft,
} from "./playgroundModel";

const SAMPLE_MODELS: AvailableModelDto[] = [
  {
    modelId: "gpt-4o-mini",
    displayName: "GPT-4o mini",
    inputNanoPer1m: 150_000_000,
    cachedInputNanoPer1m: 75_000_000,
    outputNanoPer1m: 600_000_000,
  },
  {
    modelId: "deepseek-r1",
    displayName: "DeepSeek R1",
    inputNanoPer1m: 550_000_000,
    cachedInputNanoPer1m: 140_000_000,
    outputNanoPer1m: 2_190_000_000,
  },
];

function makeKey(overrides: Partial<VirtualKeyDto> = {}): VirtualKeyDto {
  return {
    id: "vk_main",
    name: "主力研发 Key",
    keyMask: "sk-pilot-7f3a...9c1d",
    enabled: true,
    rpmLimit: 240,
    quotaLimitNanoUsd: 50_000_000_000,
    quotaUsedNanoUsd: 1_000_000_000,
    allowedModels: [],
    expiresAtMs: null,
    version: 1,
    lastUsedAtMs: null,
    createdAtMs: 1_765_000_000_000,
    updatedAtMs: 1_765_000_000_000,
    ...overrides,
  };
}

function makeDraft(overrides: Partial<PlaygroundDraft> = {}): PlaygroundDraft {
  return {
    model: "gpt-4o-mini",
    credentialMode: "keyId",
    virtualKeyId: "vk_main",
    rawApiKey: "",
    maxTokens: 1024,
    temperature: 0.7,
    stream: true,
    systemPrompt: "You are a concise assistant.",
    userPrompt: "Explain fixed-point nano-USD billing.",
    ...overrides,
  };
}

describe("playgroundModel — SSE 跨 TCP chunk 半行拼接解析器", () => {
  it("跨任意字节边界（含拆开的 \\r\\n 与中文 JSON）拼装 meta / delta / done 与 : ping 心跳", () => {
    const parser = createSseFrameParser();

    // 第 1 块：注释帧 + 半截 event 行且末尾停在 \r（\r\n 被切在两块之间）
    const step1 = parser.feed(": ping\r\nevent: meta\r");
    expect(step1).toEqual([{ kind: "comment", comment: "ping" }]);

    // 第 2 块：补上 \n 与半截 JSON data
    const step2 = parser.feed('\ndata: {"requestId":"req_01","serverNowMs":1765000000000,');
    expect(step2).toEqual([]);

    // 第 3 块：闭合 meta，紧跟含 reasoning 与 content 的 delta 半截
    const step3 = parser.feed(
      '"model":"deepseek-r1","keyMask":"sk-pilot-7f3a...9c1d"}\r\n\r\nevent: delta\ndata: {"reasoning":"先算 i128",',
    );
    expect(step3).toEqual([
      {
        kind: "event",
        event: "meta",
        data: '{"requestId":"req_01","serverNowMs":1765000000000,"model":"deepseek-r1","keyMask":"sk-pilot-7f3a...9c1d"}',
      },
    ]);

    // 第 4 块：闭合 delta + 完整 done 帧
    const step4 = parser.feed(
      '"content":"向上取整"}\n\nevent: done\ndata: {"ttftMs":92,"durationMs":410,"promptTokens":18,"completionTokens":32,"isEstimatedUsage":false,"costNanoUsd":45600,"tps":78.0,"balanceAfterNanoUsd":999954400}\n\n',
    );
    expect(step4).toHaveLength(2);

    const decodedDelta = decodePlaygroundSseFrame(step4[0]!);
    expect(decodedDelta).toEqual({
      type: "delta",
      payload: { reasoning: "先算 i128", content: "向上取整" },
    });

    const decodedDone = decodePlaygroundSseFrame(step4[1]!);
    expect(decodedDone).toEqual({
      type: "done",
      payload: {
        ttftMs: 92,
        durationMs: 410,
        promptTokens: 18,
        cachedTokens: 0,
        completionTokens: 32,
        isEstimatedUsage: false,
        costNanoUsd: 45600,
        tps: 78.0,
        balanceAfterNanoUsd: 999954400,
      },
    });
  });

  it("流结束时未闭合的残缺半包不会伪造合法事件帧", () => {
    const parser = createSseFrameParser();
    expect(parser.feed('event: delta\ndata: {"content":"半截断流')).toEqual([]);
    const flushed = parser.flush();
    expect(flushed.hadTrailingIncompleteFrame).toBe(true);
    expect(flushed.frames).toEqual([]);
  });

  it("准确解码 error 事件帧（含 429 retryAfterSec）并拦截损坏 JSON", () => {
    const errDecoded = decodePlaygroundSseFrame({
      kind: "event",
      event: "error",
      data: '{"code":"RATE_LIMITED","message":"触发每分钟限流","status":429,"retryAfterSec":12}',
    });
    expect(errDecoded).toEqual({
      type: "error",
      payload: {
        code: "RATE_LIMITED",
        message: "触发每分钟限流",
        status: 429,
        retryAfterSec: 12,
      },
    });

    const badJson = decodePlaygroundSseFrame({
      kind: "event",
      event: "delta",
      data: "{broken-json",
    });
    expect(badJson.type).toBe("parse_error");
  });
});

describe("playgroundModel — 7 态状态机转换与异常断流 interrupted 铁律", () => {
  it("完整覆盖 idle -> connecting -> streaming -> ok 正常结算流", () => {
    let state = createInitialRunState();
    expect(state.phase).toBe("idle");
    expect(getPhaseBadgeMeta(state).label).toBe("就绪");

    state = transitionRunState(state, {
      type: "START",
      model: "gpt-4o-mini",
      keyMask: "sk-pilot-7f3a...9c1d",
      nowMs: 1000,
    });
    expect(state.phase).toBe("connecting");
    expect(getPhaseBadgeMeta(state).label).toContain("连接中");

    state = transitionRunState(state, {
      type: "META",
      payload: {
        requestId: "req_123",
        serverNowMs: 1050,
        model: "gpt-4o-mini",
        keyMask: "sk-pilot-7f3a...9c1d",
      },
    });
    expect(state.phase).toBe("connecting");
    expect(state.requestId).toBe("req_123");

    state = transitionRunState(state, {
      type: "DELTA_BATCH",
      batch: [
        { reasoning: "思考步骤 1。" },
        { content: "Pilot " },
        { content: "Gate 响应正文。" },
      ],
    });
    expect(state.phase).toBe("streaming");
    expect(state.reasoning).toBe("思考步骤 1。");
    expect(state.content).toBe("Pilot Gate 响应正文。");
    expect(getPhaseBadgeMeta(state).label).toBe("流式生成中");

    state = transitionRunState(state, {
      type: "DONE",
      payload: {
        ttftMs: 88,
        durationMs: 360,
        promptTokens: 12,
        cachedTokens: 0,
        completionTokens: 20,
        isEstimatedUsage: true,
        costNanoUsd: 19_200,
        tps: 55.5,
        balanceAfterNanoUsd: 49_980_800,
      },
    });
    expect(state.phase).toBe("ok");
    expect(getPhaseBadgeMeta(state)).toMatchObject({
      variant: "ok",
      pixel: true,
      label: "200 OK",
    });

    // 正常闭合后再收到 STREAM_CLOSED 保持 ok 不变
    const afterClose = transitionRunState(state, { type: "STREAM_CLOSED" });
    expect(afterClose.phase).toBe("ok");
  });

  it("底层 HTTP 流在未收到 done 且未收到 error 时闭合，严格判定为 interrupted 并完整保留已收正文", () => {
    let state = createInitialRunState();
    state = transitionRunState(state, {
      type: "START",
      model: "gpt-4o",
      keyMask: "sk-pilot-7f3a...9c1d",
      nowMs: 2000,
    });
    state = transitionRunState(state, {
      type: "DELTA_BATCH",
      batch: [{ reasoning: "半截思考", content: "已生成的半截正文" }],
    });
    expect(state.phase).toBe("streaming");

    state = transitionRunState(state, { type: "STREAM_CLOSED" });
    expect(state.phase).toBe("interrupted");
    expect(state.content).toBe("已生成的半截正文");
    expect(state.reasoning).toBe("半截思考");
    expect(state.error?.code).toBe("STREAM_INTERRUPTED");
    expect(getPhaseBadgeMeta(state).label).toBe("连接异常中断");
  });

  it("用户主动点击停止 (STOP) 平滑切为 stopped，保留正文且不误判为 interrupted 或 error", () => {
    let state = createInitialRunState();
    state = transitionRunState(state, {
      type: "START",
      model: "gpt-4o-mini",
      keyMask: "sk-pilot-7f3a...9c1d",
      nowMs: 3000,
    });
    state = transitionRunState(state, {
      type: "DELTA_BATCH",
      batch: [{ content: "前两句保留。" }],
    });
    state = transitionRunState(state, { type: "STOP" });
    expect(state.phase).toBe("stopped");
    expect(state.content).toBe("前两句保留。");
    expect(state.error).toBeNull();
    expect(getPhaseBadgeMeta(state).label).toBe("已手动停止");

    // 紧随其后的流关闭绝不覆盖 stopped
    state = transitionRunState(state, { type: "STREAM_CLOSED" });
    expect(state.phase).toBe("stopped");
  });

  it("流中或首包收到 error 帧切为 error，保留已有正文并携带 429 retryAfterSec", () => {
    let state = createInitialRunState();
    state = transitionRunState(state, {
      type: "START",
      model: "rate-limit-429",
      keyMask: "sk-pilot-7f3a...9c1d",
      nowMs: 4000,
    });
    state = transitionRunState(state, {
      type: "DELTA_BATCH",
      batch: [{ content: "部分数据" }],
    });
    state = transitionRunState(state, {
      type: "ERROR",
      error: {
        code: "RATE_LIMITED",
        message: "子 Key 触发每分钟请求速率上限",
        status: 429,
        retryAfterSec: 12,
      },
    });
    expect(state.phase).toBe("error");
    expect(state.content).toBe("部分数据");
    expect(state.error?.retryAfterSec).toBe(12);
    expect(getPhaseBadgeMeta(state)).toMatchObject({
      variant: "warn",
      label: "错误 429",
    });
  });
});

describe("playgroundModel — 元信息胶囊无值不占位与禁 NaN 保护", () => {
  it("idle 态返回空胶囊数组，done 态精确展示全部指标且标注精确/兜底估算，非法 NaN 自动过滤", () => {
    const idleState = createInitialRunState();
    expect(buildMetadataCapsules(idleState)).toEqual([]);

    let doneState = transitionRunState(idleState, {
      type: "START",
      model: "gpt-4o-mini",
      keyMask: "sk-pilot-7f3a...9c1d",
      nowMs: 1000,
    });
    doneState = transitionRunState(doneState, {
      type: "DONE",
      payload: {
        ttftMs: 94,
        durationMs: 420,
        promptTokens: 24,
        cachedTokens: 12,
        completionTokens: 68,
        isEstimatedUsage: true,
        costNanoUsd: 45_600,
        tps: Number.NaN, // 故意注入异常 NaN 验证绝不产出 "NaN"
        balanceAfterNanoUsd: 42_000_000_000,
      },
    });

    const capsules = buildMetadataCapsules(doneState);
    const serialized = JSON.stringify(capsules);
    expect(serialized).not.toContain("NaN");
    expect(capsules.some((c) => c.id === "tps")).toBe(false);
    expect(capsules.find((c) => c.id === "tokens")?.value).toContain("兜底估算");
    expect(capsules.find((c) => c.id === "tokens")?.value).toContain("缓存 12");
    expect(capsules.find((c) => c.id === "cost")?.value).toBe("$0.000046");
  });
});

describe("playgroundModel — 零内联 HTML 拼接结构化代码分词器与密钥脱敏铁律", () => {
  it("粘贴真实 sk-pilot-... 明文时，预览分词结果只输出掩码，绝不泄露完整明文且还原为合法命令", () => {
    const rawSecret = "sk-pilot-7f3a8b9c0d1e2f3a9c1d";
    const masked = maskApiKeyForPreview(rawSecret);
    expect(masked).toBe("sk-pilot-7f3a...9c1d");
    expect(masked).not.toContain("8b9c0d1e2f3a");

    const draft = makeDraft({
      credentialMode: "rawKey",
      rawApiKey: rawSecret,
      userPrompt: "It's $(whoami) test",
    });

    const curlTokens = buildCurlTokens({
      baseUrl: "http://127.0.0.1:3000/v1",
      draft,
      keyMask: null,
    });
    const curlText = tokensToPlainText(curlTokens);

    // 1. 绝不包含真实明文密钥
    expect(curlText).not.toContain(rawSecret);
    expect(curlText).toContain("sk-pilot-7f3a...9c1d");
    // 2. 包含 4 类语义高亮角色
    const kinds = new Set(curlTokens.map((t) => t.kind));
    expect(kinds.has("kw")).toBe(true);
    expect(kinds.has("flag")).toBe(true);
    expect(kinds.has("key")).toBe(true);
    expect(kinds.has("str")).toBe(true);
    // 3. 单引号在 POSIX shell -d '...' 内被安全转义为 '\''
    expect(curlText).toContain("'\\''");

    const pyTokens = buildPythonSdkTokens({
      baseUrl: "http://127.0.0.1:3000/v1",
      draft,
      keyMask: null,
    });
    const pyText = tokensToPlainText(pyTokens);
    expect(pyText).not.toContain(rawSecret);
    expect(pyText).toContain('api_key="sk-pilot-7f3a...9c1d"');
    expect(pyText).toContain("from openai import OpenAI");
    expect(pyText).toContain("stream=True");

    const claudeDraft = makeDraft({
      model: "claude-opus-5-5",
      credentialMode: "rawKey",
      rawApiKey: rawSecret,
      userPrompt: "It's $(whoami) Claude test",
    });

    const claudeCurlTokens = buildClaudeCurlTokens({
      baseUrl: "http://127.0.0.1:3000/v1",
      draft: claudeDraft,
      keyMask: null,
    });
    const claudeCurlText = tokensToPlainText(claudeCurlTokens);
    expect(claudeCurlText).not.toContain(rawSecret);
    expect(claudeCurlText).toContain("http://127.0.0.1:3000/v1/messages");
    expect(claudeCurlText).not.toContain("/v1/v1");
    expect(claudeCurlText).toContain('x-api-key: sk-pilot-7f3a...9c1d');
    expect(claudeCurlText).toContain("anthropic-version: 2023-06-01");
    expect(claudeCurlText).toContain('"system": "You are a concise assistant."');
    expect(claudeCurlText).toContain("'\\''");

    const antPyStreamText = tokensToPlainText(
      buildAnthropicSdkTokens({
        baseUrl: "http://127.0.0.1:3000/v1",
        draft: claudeDraft,
        keyMask: null,
      }),
    );
    expect(antPyStreamText).not.toContain(rawSecret);
    expect(antPyStreamText).toContain("from anthropic import Anthropic");
    expect(antPyStreamText).toContain('base_url="http://127.0.0.1:3000"');
    expect(antPyStreamText).toContain('api_key="sk-pilot-7f3a...9c1d"');
    expect(antPyStreamText).toContain("client.messages.stream(");

    const antPyNonStreamText = tokensToPlainText(
      buildAnthropicSdkTokens({
        baseUrl: "http://127.0.0.1:3000",
        draft: { ...claudeDraft, stream: false, systemPrompt: "" },
        keyMask: null,
      }),
    );
    expect(antPyNonStreamText).toContain("client.messages.create(");
    expect(antPyNonStreamText).not.toContain("system=");
    expect(antPyNonStreamText).toContain("print(message.content[0].text)");
  });

  it("子 Key 可用性过滤、草稿校验与请求体构造严格二选一 virtualKeyId / rawApiKey", () => {
    const nowMs = 1_765_000_500_000;
    const keys = [
      makeKey({ id: "vk_ok", enabled: true }),
      makeKey({ id: "vk_off", enabled: false }),
      makeKey({ id: "vk_exp", enabled: true, expiresAtMs: nowMs - 1 }),
    ];
    const usable = resolveUsableVirtualKeys(keys, nowMs);
    expect(usable.map((k) => k.id)).toEqual(["vk_ok"]);

    // 无可用 Key 时返回明确禁用原因
    const invalidNoKey = validatePlaygroundDraft(
      makeDraft({ credentialMode: "keyId", virtualKeyId: "" }),
      [],
    );
    expect(invalidNoKey.valid).toBe(false);
    expect(invalidNoKey.reason).toContain("子 Key");

    // 合法构建请求载荷（包含非空 system + user 消息）
    const validDraft = makeDraft({
      credentialMode: "keyId",
      virtualKeyId: "vk_ok",
      maxTokens: 512,
      temperature: 0.4,
    });
    expect(validatePlaygroundDraft(validDraft, usable).valid).toBe(true);
    const reqPayload = buildPlaygroundRequest(validDraft, SAMPLE_MODELS[0]?.modelId);
    expect(reqPayload).toEqual({
      virtualKeyId: "vk_ok",
      model: "gpt-4o-mini",
      messages: [
        { role: "system", content: "You are a concise assistant." },
        { role: "user", content: "Explain fixed-point nano-USD billing." },
      ],
      maxTokens: 512,
      temperature: 0.4,
      stream: true,
    });
    expect("rawApiKey" in reqPayload).toBe(false);
  });
});
