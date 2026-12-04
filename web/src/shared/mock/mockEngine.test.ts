import { describe, expect, it } from "vitest";

import type {
  AdminTenantsResponse,
  ApiErrorEnvelope,
  BootstrapResponse,
  CreateKeyResponse,
  ListChannelsResponse,
  ListKeysResponse,
  ListLogsResponse,
  RedeemResponse,
  TestChannelResponse,
  UpdateKeyResponse,
  WalletOverviewResponse,
} from "../types";
import { createMockEngine, parseSseStream } from "./mockEngine";

function extractCookiePair(setCookie: string | undefined): string {
  if (!setCookie) return "";
  return setCookie.split(";")[0] ?? "";
}

describe("mockEngine.ts — 全栈 REST / SSE / 乐观锁 / 安全头与 6 态契约测试", () => {
  it("区分 401 INVALID_CREDENTIALS 与 401 SESSION_EXPIRED，且超过频次返回 429 + Retry-After", async () => {
    const engine = createMockEngine({ adminPath: "/console", autoLoginDefault: false });

    // 1. 未携带会话访问 /api/bootstrap -> 401 SESSION_EXPIRED
    const unauthRes = await engine.handleRequest({
      method: "GET",
      url: "/console/api/bootstrap",
      headers: { host: "127.0.0.1:5173" },
    });
    expect(unauthRes.status).toBe(401);
    const unauthBody = JSON.parse(unauthRes.body) as ApiErrorEnvelope;
    expect(unauthBody.error.code).toBe("SESSION_EXPIRED");
    expect(typeof unauthBody.serverNowMs).toBe("number");

    // 2. 错误密码登录 -> 401 INVALID_CREDENTIALS
    const badLogin = await engine.handleRequest({
      method: "POST",
      url: "/console/api/auth/login",
      headers: { host: "127.0.0.1:5173", "content-type": "application/json" },
      body: JSON.stringify({ email: "admin@pilot.local", password: "wrong-password" }),
    });
    expect(badLogin.status).toBe(401);
    const badLoginBody = JSON.parse(badLogin.body) as ApiErrorEnvelope;
    expect(badLoginBody.error.code).toBe("INVALID_CREDENTIALS");

    // 3. 速率限制触发 -> 429 RATE_LIMITED 且必含 Retry-After 头
    const rateLimited = await engine.handleRequest({
      method: "POST",
      url: "/console/api/auth/login",
      headers: {
        host: "127.0.0.1:5173",
        "content-type": "application/json",
        "x-mock-rate-limit": "15",
      },
      body: JSON.stringify({ email: "admin@pilot.local", password: "wrong-password" }),
    });
    expect(rateLimited.status).toBe(429);
    expect(rateLimited.headers["retry-after"]).toBe("15");
    const rlBody = JSON.parse(rateLimited.body) as ApiErrorEnvelope;
    expect(rlBody.error.code).toBe("RATE_LIMITED");
  });

  it("强制执行 Origin/Host 同源与 X-CSRF-Token 双重校验，普通用户访问 /api/admin/* 返回 403 FORBIDDEN", async () => {
    const engine = createMockEngine({ adminPath: "/console", autoLoginDefault: false });

    // 登录普通租户账号
    const loginRes = await engine.handleRequest({
      method: "POST",
      url: "/console/api/auth/login",
      headers: { host: "127.0.0.1:5173", "content-type": "application/json" },
      body: JSON.stringify({ email: "alice@pilot.local", password: "pilot-user-123" }),
    });
    expect(loginRes.status).toBe(200);
    const cookie = extractCookiePair(loginRes.headers["set-cookie"]);
    const boot = JSON.parse(loginRes.body) as BootstrapResponse;
    expect(boot.session.role).toBe("user");

    // Origin 不匹配 -> 403
    const badOrigin = await engine.handleRequest({
      method: "POST",
      url: "/console/api/keys",
      headers: {
        host: "127.0.0.1:5173",
        origin: "https://evil.example.com",
        cookie,
        "x-csrf-token": boot.session.csrfToken,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        name: "Test",
        rpmLimit: 60,
        quotaLimitNanoUsd: null,
        allowedModels: [],
        expiresAtMs: null,
      }),
    });
    expect(badOrigin.status).toBe(403);

    // 缺失或错误 X-CSRF-Token -> 403
    const badCsrf = await engine.handleRequest({
      method: "POST",
      url: "/console/api/keys",
      headers: {
        host: "127.0.0.1:5173",
        origin: "http://127.0.0.1:5173",
        cookie,
        "x-csrf-token": "wrong-token",
        "content-type": "application/json",
      },
      body: JSON.stringify({
        name: "Test",
        rpmLimit: 60,
        quotaLimitNanoUsd: null,
        allowedModels: [],
        expiresAtMs: null,
      }),
    });
    expect(badCsrf.status).toBe(403);

    // 普通用户越权访问 /api/admin/channels -> 403 FORBIDDEN
    const adminForbidden = await engine.handleRequest({
      method: "GET",
      url: "/console/api/admin/channels",
      headers: { host: "127.0.0.1:5173", cookie },
    });
    expect(adminForbidden.status).toBe(403);
    const adminForbiddenBody = JSON.parse(adminForbidden.body) as ApiErrorEnvelope;
    expect(adminForbiddenBody.error.code).toBe("FORBIDDEN");

    // 登出返回 204 严格零字节空体
    const logoutRes = await engine.handleRequest({
      method: "POST",
      url: "/console/api/auth/logout",
      headers: {
        host: "127.0.0.1:5173",
        cookie,
        "x-csrf-token": boot.session.csrfToken,
      },
    });
    expect(logoutRes.status).toBe(204);
    expect(logoutRes.body).toBe("");
  });

  it("保证子 Key 创建明文仅返回一次、写后读一致性、412 乐观锁保护与 DELETE 204 零字节", async () => {
    const engine = createMockEngine({ adminPath: "/console" });

    const bootRes = await engine.handleRequest({
      method: "GET",
      url: "/console/api/bootstrap",
      headers: { host: "127.0.0.1:5173" },
    });
    expect(bootRes.status).toBe(200);
    const boot = JSON.parse(bootRes.body) as BootstrapResponse;
    const csrf = boot.session.csrfToken;

    // 1. 创建子 Key -> 201 唯一一次返回 plaintextKey
    const createRes = await engine.handleRequest({
      method: "POST",
      url: "/console/api/keys",
      headers: {
        host: "127.0.0.1:5173",
        "x-csrf-token": csrf,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        name: "CI Pipeline Key",
        rpmLimit: 120,
        quotaLimitNanoUsd: 5_000_000_000,
        allowedModels: ["gpt-6.2-sol"],
        expiresAtMs: null,
      }),
    });
    expect(createRes.status).toBe(201);
    const created = JSON.parse(createRes.body) as CreateKeyResponse;
    expect(created.plaintextKey.startsWith("sk-pilot-")).toBe(true);
    expect(created.key.version).toBe(1);

    // 2. 写后读一致性，且列表绝不包含 plaintextKey
    const listRes = await engine.handleRequest({
      method: "GET",
      url: "/console/api/keys",
      headers: { host: "127.0.0.1:5173" },
    });
    const listBody = JSON.parse(listRes.body) as ListKeysResponse;
    const found = listBody.keys.find((k) => k.id === created.key.id);
    expect(found?.name).toBe("CI Pipeline Key");
    expect("plaintextKey" in (found ?? {})).toBe(false);

    // 3. 正确 expectedVersion 更新 -> 200 且 version 递增为 2
    const patchOk = await engine.handleRequest({
      method: "PATCH",
      url: `/console/api/keys/${created.key.id}`,
      headers: {
        host: "127.0.0.1:5173",
        "x-csrf-token": csrf,
        "content-type": "application/json",
      },
      body: JSON.stringify({ expectedVersion: 1, rpmLimit: 240 }),
    });
    expect(patchOk.status).toBe(200);
    const patched = JSON.parse(patchOk.body) as UpdateKeyResponse;
    expect(patched.key.version).toBe(2);
    expect(patched.key.rpmLimit).toBe(240);

    // 4. 过期 expectedVersion 更新 -> 412 CONFLICT_STALE_VERSION
    const patchStale = await engine.handleRequest({
      method: "PATCH",
      url: `/console/api/keys/${created.key.id}`,
      headers: {
        host: "127.0.0.1:5173",
        "x-csrf-token": csrf,
        "content-type": "application/json",
      },
      body: JSON.stringify({ expectedVersion: 1, rpmLimit: 300 }),
    });
    expect(patchStale.status).toBe(412);
    const staleErr = JSON.parse(patchStale.body) as ApiErrorEnvelope;
    expect(staleErr.error.code).toBe("CONFLICT_STALE_VERSION");

    // 5. 删除子 Key -> 204 零字节，且再次列表不可见
    const delRes = await engine.handleRequest({
      method: "DELETE",
      url: `/console/api/keys/${created.key.id}`,
      headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf },
    });
    expect(delRes.status).toBe(204);
    expect(delRes.body).toBe("");

    const afterDelList = JSON.parse(
      (
        await engine.handleRequest({
          method: "GET",
          url: "/console/api/keys",
          headers: { host: "127.0.0.1:5173" },
        })
      ).body,
    ) as ListKeysResponse;
    expect(afterDelList.keys.some((k) => k.id === created.key.id)).toBe(false);
  });

  it("覆盖钱包兑换幂等防重（409）、渠道 SSRF 拦截与冷却清除、日志键集游标分页", async () => {
    const engine = createMockEngine({ adminPath: "/console" });
    const boot = JSON.parse(
      (await engine.handleRequest({ method: "GET", url: "/console/api/bootstrap", headers: { host: "127.0.0.1:5173" } }))
        .body,
    ) as BootstrapResponse;
    const csrf = boot.session.csrfToken;

    // 兑换有效充值码 -> 200，重复兑换 -> 409 CONFLICT_ALREADY_USED
    const redeem1 = await engine.handleRequest({
      method: "POST",
      url: "/console/api/wallet/redeem",
      headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf, "content-type": "application/json" },
      body: JSON.stringify({ code: "PILOT-GIFT-10USD" }),
    });
    expect(redeem1.status).toBe(200);
    const redeemBody = JSON.parse(redeem1.body) as RedeemResponse;
    expect(redeemBody.redeemedNanoUsd).toBe(10_000_000_000);

    const redeemDup = await engine.handleRequest({
      method: "POST",
      url: "/console/api/wallet/redeem",
      headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf, "content-type": "application/json" },
      body: JSON.stringify({ code: "PILOT-GIFT-10USD" }),
    });
    expect(redeemDup.status).toBe(409);
    expect((JSON.parse(redeemDup.body) as ApiErrorEnvelope).error.code).toBe("CONFLICT_ALREADY_USED");

    // 渠道创建拦截 SSRF 内网与元数据地址
    for (const blockedUrl of ["http://127.0.0.1:8080/v1", "http://169.254.169.254/latest", "http://192.168.1.10/v1"]) {
      const ssrfRes = await engine.handleRequest({
        method: "POST",
        url: "/console/api/admin/channels",
        headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf, "content-type": "application/json" },
        body: JSON.stringify({
          name: "Bad Upstream",
          baseUrl: blockedUrl,
          priority: 1,
          weight: 100,
          modelMap: {},
        }),
      });
      expect(ssrfRes.status).toBe(400);
      expect((JSON.parse(ssrfRes.body) as ApiErrorEnvelope).error.code).toBe("SSRF_BLOCKED");
    }

    // 渠道冷却清除
    const channelsRes = await engine.handleRequest({
      method: "GET",
      url: "/console/api/admin/channels?__scenario=degraded",
      headers: { host: "127.0.0.1:5173" },
    });
    const channels = (JSON.parse(channelsRes.body) as ListChannelsResponse).channels;
    const coolingChannel = channels.find((ch) => ch.keys.some((k) => k.cooldownUntilMs !== null));
    expect(coolingChannel).toBeDefined();
    const coolingKey = coolingChannel?.keys.find((k) => k.cooldownUntilMs !== null);
    expect(coolingKey).toBeDefined();

    const clearRes = await engine.handleRequest({
      method: "POST",
      url: `/console/api/admin/channels/${coolingChannel?.id}/keys/${coolingKey?.id}/clear-cooldown`,
      headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf },
    });
    expect(clearRes.status).toBe(200);

    // 键集游标分页无重叠推进
    const page1 = JSON.parse(
      (
        await engine.handleRequest({
          method: "GET",
          url: "/console/api/logs?limit=5",
          headers: { host: "127.0.0.1:5173" },
        })
      ).body,
    ) as ListLogsResponse;
    expect(page1.items.length).toBe(5);
    expect(page1.nextCursor).not.toBeNull();

    const page2 = JSON.parse(
      (
        await engine.handleRequest({
          method: "GET",
          url: `/console/api/logs?limit=5&cursor=${encodeURIComponent(page1.nextCursor ?? "")}`,
          headers: { host: "127.0.0.1:5173" },
        })
      ).body,
    ) as ListLogsResponse;
    expect(page2.items.length).toBeGreaterThan(0);
    const page1Ids = new Set(page1.items.map((item) => item.id));
    expect(page2.items.every((item) => !page1Ids.has(item.id))).toBe(true);
  });

  it("支持全部 6 类界面态场景切换，且完整输出 Playground 与管理端 Live 标准 SSE 分帧", async () => {
    const engine = createMockEngine({ adminPath: "/console" });
    const boot = JSON.parse(
      (await engine.handleRequest({ method: "GET", url: "/console/api/bootstrap", headers: { host: "127.0.0.1:5173" } }))
        .body,
    ) as BootstrapResponse;
    const csrf = boot.session.csrfToken;

    // 1. empty 态
    const emptyKeys = JSON.parse(
      (
        await engine.handleRequest({
          method: "GET",
          url: "/console/api/keys?__scenario=empty",
          headers: { host: "127.0.0.1:5173" },
        })
      ).body,
    ) as ListKeysResponse;
    expect(emptyKeys.keys).toHaveLength(0);

    const emptyWallet = JSON.parse(
      (
        await engine.handleRequest({
          method: "GET",
          url: "/console/api/wallet/overview?__scenario=empty",
          headers: { host: "127.0.0.1:5173" },
        })
      ).body,
    ) as WalletOverviewResponse;
    expect(emptyWallet.balanceNanoUsd).toBe(0);
    expect(emptyWallet.buckets).toHaveLength(14);

    // 2. filtered-empty 态
    const filteredLogs = JSON.parse(
      (
        await engine.handleRequest({
          method: "GET",
          url: "/console/api/logs",
          headers: { host: "127.0.0.1:5173", "x-mock-scenario": "filtered-empty" },
        })
      ).body,
    ) as ListLogsResponse;
    expect(filteredLogs.items).toHaveLength(0);

    // 3. dense 态（通过 POST /api/__mock/scenario 切换）
    await engine.handleRequest({
      method: "POST",
      url: "/console/api/__mock/scenario",
      headers: { host: "127.0.0.1:5173", "content-type": "application/json" },
      body: JSON.stringify({ scenario: "dense" }),
    });
    const denseKeys = JSON.parse(
      (await engine.handleRequest({ method: "GET", url: "/console/api/keys", headers: { host: "127.0.0.1:5173" } })).body,
    ) as ListKeysResponse;
    expect(denseKeys.keys.length).toBeGreaterThanOrEqual(20);

    // 4. offline 态与切回 default 恢复
    await engine.handleRequest({
      method: "POST",
      url: "/console/api/__mock/scenario",
      headers: { host: "127.0.0.1:5173", "content-type": "application/json" },
      body: JSON.stringify({ scenario: "offline" }),
    });
    const offlineRes = await engine.handleRequest({
      method: "GET",
      url: "/console/api/bootstrap",
      headers: { host: "127.0.0.1:5173" },
    });
    expect(offlineRes.status).toBe(503);

    // 5. session-expired 态
    const expiredRes = await engine.handleRequest({
      method: "GET",
      url: "/console/api/bootstrap?__scenario=session-expired",
      headers: { host: "127.0.0.1:5173" },
    });
    expect(expiredRes.status).toBe(401);
    expect((JSON.parse(expiredRes.body) as ApiErrorEnvelope).error.code).toBe("SESSION_EXPIRED");

    // 切回 default 验证 SSE 流
    await engine.handleRequest({
      method: "POST",
      url: "/console/api/__mock/scenario",
      headers: { host: "127.0.0.1:5173", "content-type": "application/json" },
      body: JSON.stringify({ scenario: "default" }),
    });

    const keysDefault = JSON.parse(
      (await engine.handleRequest({ method: "GET", url: "/console/api/keys", headers: { host: "127.0.0.1:5173" } })).body,
    ) as ListKeysResponse;
    const firstKeyId = keysDefault.keys[0]?.id;

    // 6. Playground 标准 SSE 分帧 (meta -> delta+ -> done + : ping)
    const sseRes = await engine.handleRequest({
      method: "POST",
      url: "/console/api/playground/completions",
      headers: {
        host: "127.0.0.1:5173",
        "x-csrf-token": csrf,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        virtualKeyId: firstKeyId,
        model: "gpt-6.2-sol",
        messages: [{ role: "user", content: "Hello Pilot Gate" }],
        stream: true,
      }),
    });
    expect(sseRes.status).toBe(200);
    expect(sseRes.headers["content-type"]).toContain("text/event-stream");
    expect(sseRes.body).toContain(": ping");

    const frames = parseSseStream(sseRes.body);
    expect(frames.some((f) => f.event === "meta")).toBe(true);
    expect(frames.some((f) => f.event === "delta")).toBe(true);
    expect(frames.some((f) => f.event === "done")).toBe(true);

    // 7. 管理端实时流量 SSE 首包 meta + : ping + tick
    const liveSseRes = await engine.handleRequest({
      method: "GET",
      url: "/console/api/admin/live/sse",
      headers: { host: "127.0.0.1:5173" },
    });
    expect(liveSseRes.status).toBe(200);
    expect(liveSseRes.headers["content-type"]).toContain("text/event-stream");
    expect(liveSseRes.body).toContain(": ping");
    const liveFrames = parseSseStream(liveSseRes.body);
    expect(liveFrames[0]?.event).toBe("meta");
  });

  it("W10: Mock 对齐后端错误码（停用账号登录 403 FORBIDDEN、已核销邀请码 400 CODE_INVALID、畸形 URL 编码不崩溃）", async () => {
    const engine = createMockEngine({ adminPath: "/console" });
    const boot = JSON.parse(
      (await engine.handleRequest({ method: "GET", url: "/console/api/bootstrap", headers: { host: "127.0.0.1:5173" } })).body,
    ) as BootstrapResponse;
    const csrf = boot.session.csrfToken;

    // 1. 畸形百分号编码路径参数返回 400 VALIDATION_FAILED 而不抛未捕获 URIError
    const badUriRes = await engine.handleRequest({
      method: "PUT",
      url: "/console/api/admin/pricings/%E0%A4%A",
      headers: {
        host: "127.0.0.1:5173",
        "x-csrf-token": csrf,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        displayName: "Bad",
        inputNanoPer1m: 100,
        outputNanoPer1m: 100,
        enabled: true,
      }),
    });
    expect(badUriRes.status).toBe(400);

    // 2. 停用 alice 账号后尝试登录返回 403 FORBIDDEN（与 Rust auth::login_handler 对齐）
    const tenantsRes = JSON.parse(
      (await engine.handleRequest({ method: "GET", url: "/console/api/admin/tenants", headers: { host: "127.0.0.1:5173" } })).body,
    ) as { users: Array<{ id: string; email: string }> };
    const alice = tenantsRes.users.find((u) => u.email === "alice@pilot.local");
    expect(alice).toBeDefined();

    await engine.handleRequest({
      method: "PATCH",
      url: `/console/api/admin/tenants/users/${alice?.id ?? ""}/status`,
      headers: {
        host: "127.0.0.1:5173",
        "x-csrf-token": csrf,
        "content-type": "application/json",
      },
      body: JSON.stringify({ status: "disabled" }),
    });

    const disabledLogin = await engine.handleRequest({
      method: "POST",
      url: "/console/api/auth/login",
      headers: { host: "127.0.0.1:5173", "content-type": "application/json" },
      body: JSON.stringify({ email: "alice@pilot.local", password: "pilot-user-123" }),
    });
    expect(disabledLogin.status).toBe(403);
    expect((JSON.parse(disabledLogin.body) as ApiErrorEnvelope).error.code).toBe("FORBIDDEN");

    // 3. 签发一次性邀请码核销后再次注册返回 400 CODE_INVALID（与 Rust auth::repo 对齐）
    const invRes = JSON.parse(
      (
        await engine.handleRequest({
          method: "POST",
          url: "/console/api/admin/codes/invites",
          headers: {
            host: "127.0.0.1:5173",
            "x-csrf-token": csrf,
            "content-type": "application/json",
          },
          body: JSON.stringify({ count: 1 }),
        })
      ).body,
    ) as { codes: Array<{ code: string }> };
    const code = invRes.codes[0]?.code ?? "";

    const reg1 = await engine.handleRequest({
      method: "POST",
      url: "/console/api/auth/register",
      headers: { host: "127.0.0.1:5173", "content-type": "application/json" },
      body: JSON.stringify({
        email: "u1.new@pilot.local",
        displayName: "U1",
        password: "Password#2026",
        inviteCode: code,
      }),
    });
    expect(reg1.status).toBe(201);

    const reg2 = await engine.handleRequest({
      method: "POST",
      url: "/console/api/auth/register",
      headers: { host: "127.0.0.1:5173", "content-type": "application/json" },
      body: JSON.stringify({
        email: "u2.new@pilot.local",
        displayName: "U2",
        password: "Password#2026",
        inviteCode: code,
      }),
    });
    expect(reg2.status).toBe(400);
    expect((JSON.parse(reg2.body) as ApiErrorEnvelope).error.code).toBe("CODE_INVALID");
  });

  it("Slice 8: 支持渠道 injectIncludeUsage、模型缓存命中折扣单价 cachedInputNanoPer1m 与 Playground/日志 cachedTokens", async () => {
    const engine = createMockEngine({ adminPath: "/console" });
    const boot = JSON.parse(
      (await engine.handleRequest({ method: "GET", url: "/console/api/bootstrap", headers: { host: "127.0.0.1:5173" } })).body,
    ) as BootstrapResponse;
    const csrf = boot.session.csrfToken;
    expect(boot.availableModels.find((m) => m.modelId === "gpt-6.2-astra")?.cachedInputNanoPer1m).toBe(
      400_000_000,
    );
    expect(
      boot.availableModels.find((m) => m.modelId === "text-embedding-3-small")?.cachedInputNanoPer1m,
    ).toBeNull();

    // 1. 新建渠道支持显式传入 injectIncludeUsage: false，且支持 PATCH 切换
    const createCh = await engine.handleRequest({
      method: "POST",
      url: "/console/api/admin/channels",
      headers: {
        host: "127.0.0.1:5173",
        "x-csrf-token": csrf,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        name: "Strict Legacy Upstream",
        baseUrl: "https://api.example.com/v1",
        priority: 3,
        weight: 50,
        injectIncludeUsage: false,
        modelMap: {},
      }),
    });
    expect(createCh.status).toBe(201);
    const chJson = JSON.parse(createCh.body) as { channel: { id: string; injectIncludeUsage: boolean; version: number } };
    expect(chJson.channel.injectIncludeUsage).toBe(false);

    const patchCh = await engine.handleRequest({
      method: "PATCH",
      url: `/console/api/admin/channels/${chJson.channel.id}`,
      headers: {
        host: "127.0.0.1:5173",
        "x-csrf-token": csrf,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        expectedVersion: chJson.channel.version,
        injectIncludeUsage: true,
      }),
    });
    expect(patchCh.status).toBe(200);
    expect((JSON.parse(patchCh.body) as { channel: { injectIncludeUsage: boolean } }).channel.injectIncludeUsage).toBe(true);

    // 2. PUT /admin/pricings/:id 持久化 cachedInputNanoPer1m 并拒绝负数
    const badPrice = await engine.handleRequest({
      method: "PUT",
      url: "/console/api/admin/pricings/text-embedding-3-small",
      headers: {
        host: "127.0.0.1:5173",
        "x-csrf-token": csrf,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        displayName: "Embedding Small",
        inputNanoPer1m: 20_000_000,
        cachedInputNanoPer1m: -1,
        outputNanoPer1m: 0,
        enabled: true,
      }),
    });
    expect(badPrice.status).toBe(400);

    const okPrice = await engine.handleRequest({
      method: "PUT",
      url: "/console/api/admin/pricings/deepseek-v4-flash",
      headers: {
        host: "127.0.0.1:5173",
        "x-csrf-token": csrf,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        displayName: "DeepSeek V4 Flash",
        inputNanoPer1m: 300_000_000,
        cachedInputNanoPer1m: 6_000_000,
        outputNanoPer1m: 1_200_000_000,
        enabled: true,
      }),
    });
    expect(okPrice.status).toBe(200);
    expect(
      (JSON.parse(okPrice.body) as { pricing: { cachedInputNanoPer1m: number | null } }).pricing
        .cachedInputNanoPer1m,
    ).toBe(6_000_000);
  });

  it("支持 v0.3 运维接口：本人改密、重置租户密码、券码作废防核销、渠道协议测活与有界租户汇总", async () => {
    const engine = createMockEngine({ adminPath: "/console" });
    const boot = JSON.parse(
      (
        await engine.handleRequest({
          method: "GET",
          url: "/console/api/bootstrap",
          headers: { host: "127.0.0.1:5173" },
        })
      ).body,
    ) as BootstrapResponse;
    const csrf = boot.session.csrfToken;

    // 1. 数据面 /v1/models 支持 x-api-key 鉴权
    const modelsRes = await engine.handleRequest({
      method: "GET",
      url: "/v1/models",
      headers: { host: "127.0.0.1:5173", "x-api-key": "sk-pilot-7f3a8b9c0d1e2f3a9c1d" },
    });
    expect(modelsRes.status).toBe(200);

    // 2. 本人改密：错密返回 401 INVALID_CREDENTIALS，正确改密返回 200
    const badPw = await engine.handleRequest({
      method: "POST",
      url: "/console/api/auth/password",
      headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf, "content-type": "application/json" },
      body: JSON.stringify({ currentPassword: "wrong-password", newPassword: "NewStrongPass#2026" }),
    });
    expect(badPw.status).toBe(401);
    expect((JSON.parse(badPw.body) as ApiErrorEnvelope).error.code).toBe("INVALID_CREDENTIALS");

    const okPw = await engine.handleRequest({
      method: "POST",
      url: "/console/api/auth/password",
      headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf, "content-type": "application/json" },
      body: JSON.stringify({ currentPassword: "pilot-admin-123", newPassword: "NewStrongPass#2026" }),
    });
    expect(okPw.status).toBe(200);

    // 3. 管理员重置租户密码：拦截重置自身，允许重置普通租户
    const selfReset = await engine.handleRequest({
      method: "POST",
      url: "/console/api/admin/tenants/users/usr_admin/reset-password",
      headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf, "content-type": "application/json" },
      body: JSON.stringify({ newPassword: "AnotherStrongPass#2026" }),
    });
    expect(selfReset.status).toBe(400);

    const aliceReset = await engine.handleRequest({
      method: "POST",
      url: "/console/api/admin/tenants/users/usr_alice/reset-password",
      headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf, "content-type": "application/json" },
      body: JSON.stringify({ newPassword: "AliceResetPass#2026" }),
    });
    expect(aliceReset.status).toBe(200);

    // 4. 作废未核销兑换码与邀请码，验证核销拦截与已核销 409 保护
    const revokeUsed = await engine.handleRequest({
      method: "POST",
      url: "/console/api/admin/codes/redemptions/PILOT-GIFT-USED/revoke",
      headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf },
    });
    expect(revokeUsed.status).toBe(409);

    const revokeOk = await engine.handleRequest({
      method: "POST",
      url: "/console/api/admin/codes/redemptions/PILOT-GIFT-10USD/revoke",
      headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf },
    });
    expect(revokeOk.status).toBe(200);

    const redeemRevoked = await engine.handleRequest({
      method: "POST",
      url: "/console/api/wallet/redeem",
      headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf, "content-type": "application/json" },
      body: JSON.stringify({ code: "PILOT-GIFT-10USD" }),
    });
    expect(redeemRevoked.status).toBe(400);
    expect((JSON.parse(redeemRevoked.body) as ApiErrorEnvelope).error.code).toBe("CODE_INVALID");

    // 5. 有界 GET /admin/tenants?limit=1 仍返回精确全局 summary
    const tenantsBounded = JSON.parse(
      (
        await engine.handleRequest({
          method: "GET",
          url: "/console/api/admin/tenants?limit=1",
          headers: { host: "127.0.0.1:5173" },
        })
      ).body,
    ) as AdminTenantsResponse;
    expect(tenantsBounded.users).toHaveLength(1);
    expect(tenantsBounded.summary.totalUsers).toBe(2);
    expect(tenantsBounded.summary.unredeemedTotalNanoUsd).toBe(0);

    // 6. 渠道连通性探测 POST /admin/channels/:id/test
    const probeOk = JSON.parse(
      (
        await engine.handleRequest({
          method: "POST",
          url: "/console/api/admin/channels/ch_openai_primary/test",
          headers: { host: "127.0.0.1:5173", "x-csrf-token": csrf, "content-type": "application/json" },
          body: JSON.stringify({}),
        })
      ).body,
    ) as TestChannelResponse;
    expect(probeOk.ok).toBe(true);
    expect(probeOk.statusCode).toBe(200);
    expect(probeOk.discoveredModels.length).toBeGreaterThan(0);
  });
});
