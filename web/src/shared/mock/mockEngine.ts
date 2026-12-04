/**
 * Pilot Gate 有状态开发 Mock 引擎顶层路由门面与对外统一导出入口。
 * 具体内存状态与分域路由分别内聚于 state / auth / wallet / keys / channels / logsAndSse 子模块。
 */

import type { MockScenario } from "../types.ts";
import { handleProtectedAuthRoutes, handlePublicAuthRoutes } from "./auth.ts";
import { handleChannelAndPricingRoutes, validateUpstreamUrl } from "./channels.ts";
import { handleVirtualKeyRoutes } from "./keys.ts";
import { buildLiveTickFrame, handleLogsAndSseRoutes } from "./logsAndSse.ts";
import {
  applyDegradedMutationsIfNeeded,
  type AuthenticatedContext,
  createMockStore,
  isMockScenario,
  jsonResponse,
  type MockEngine,
  type MockEngineOptions,
  type MockHttpRequest,
  type MockHttpResponse,
  normalizeHeaders,
  parseCookies,
  parseJsonBody,
  parseSseStream,
  resolveEffectiveScenario,
  resolveSession,
  type SseParsedFrame,
} from "./state.ts";
import { handleWalletAndTenantRoutes } from "./wallet.ts";

export {
  type MockEngine,
  type MockEngineOptions,
  type MockHttpRequest,
  type MockHttpResponse,
  parseSseStream,
  type SseParsedFrame,
  validateUpstreamUrl,
};

export function createMockEngine(options?: MockEngineOptions): MockEngine {
  const store = createMockStore(options);
  const apiPrefix = `${store.adminPath}/api`;

  async function handleRequest(req: MockHttpRequest): Promise<MockHttpResponse> {
    const method = req.method.toUpperCase();
    const headers = normalizeHeaders(req.headers);
    const hostHeader = headers["host"] ?? "127.0.0.1:5173";
    const urlObj = new URL(req.url, `http://${hostHeader}`);
    const pathname = urlObj.pathname;
    const cookies = parseCookies(headers["cookie"]);
    const now = store.getNow();

    // 1. 健康探针
    if (pathname === "/healthz" && method === "GET") {
      return jsonResponse(200, { status: "ok", serverNowMs: now });
    }

    // 2. 开发态 Mock 场景切换与重置端点
    if (pathname === `${apiPrefix}/__mock/scenario`) {
      if (method === "GET") {
        return jsonResponse(200, { scenario: store.activeScenario, serverNowMs: now });
      }
      if (method === "POST") {
        const body = parseJsonBody<{ scenario?: string }>(req.body);
        if (!body || !isMockScenario(body.scenario)) {
          return store.errorResponse(400, "VALIDATION_FAILED", "无效的 Mock 场景名称");
        }
        store.activeScenario = body.scenario;
        if (store.activeScenario === "degraded") applyDegradedMutationsIfNeeded(store, now);
        return jsonResponse(
          200,
          { scenario: store.activeScenario, serverNowMs: now },
          { "set-cookie": `pilot_mock_scenario=${store.activeScenario}; Path=${store.adminPath}; SameSite=Lax` },
        );
      }
    }

    if (pathname === `${apiPrefix}/__mock/reset` && method === "POST") {
      store.activeScenario = "default";
      store.seedInitialState();
      return jsonResponse(200, { status: "reset", scenario: store.activeScenario, serverNowMs: now });
    }

    // 3. 数据面 /v1/models（支持 Bearer 与 x-api-key 双鉴权头）
    if (pathname === "/v1/models" && method === "GET") {
      const auth = headers["authorization"] ?? "";
      const xApiKey = headers["x-api-key"]?.trim() ?? "";
      if (!auth.startsWith("Bearer sk-pilot-") && !xApiKey.startsWith("sk-pilot-")) {
        return jsonResponse(401, {
          error: { message: "Invalid API key", type: "invalid_request_error", code: "invalid_api_key" },
        });
      }
      return jsonResponse(200, {
        object: "list",
        data: store.pricings
          .filter((p) => p.enabled)
          .map((p) => ({
            id: p.modelId,
            object: "model",
            created: Math.floor(p.updatedAtMs / 1000),
            owned_by: "pilot-gate",
          })),
      });
    }

    if (!pathname.startsWith(`${apiPrefix}/`) && pathname !== apiPrefix) {
      return store.errorResponse(404, "NOT_FOUND", `未知路径: ${pathname}`);
    }

    const subPath = pathname.slice(apiPrefix.length) || "/";
    const scenario = resolveEffectiveScenario(store, urlObj, headers, cookies);
    if (scenario === "degraded") {
      applyDegradedMutationsIfNeeded(store, now);
    }

    // 4. 离线与显式限流仿真
    if (scenario === "offline") {
      return store.errorResponse(503, "UPSTREAM_ERROR", "网关服务暂不可达，正在等待重连");
    }

    const mockRateLimitSec = headers["x-mock-rate-limit"];
    if (mockRateLimitSec) {
      const sec = Math.max(1, Number.parseInt(mockRateLimitSec, 10) || 10);
      return store.errorResponse(429, "RATE_LIMITED", `请求过于频繁，请在 ${sec} 秒后重试`, {
        headers: { "retry-after": String(sec) },
      });
    }

    // 5. 写操作 Origin / Referer 同源校验（对齐后端 verify_same_origin）
    const isWrite = method === "POST" || method === "PUT" || method === "PATCH" || method === "DELETE";
    const sourceHeader = headers["origin"] ?? headers["referer"];
    if (isWrite && sourceHeader) {
      let sourceHost = "";
      try {
        sourceHost = new URL(sourceHeader).host;
      } catch {
        sourceHost = "__invalid__";
      }
      if (sourceHost !== hostHeader) {
        return store.errorResponse(403, "CSRF_VALIDATION_FAILED", "跨站请求来源校验失败 (Origin/Referer 与 Host 不一致)");
      }
    }

    // 6. 免登录认证接口 (login / register)
    const publicAuthRes = handlePublicAuthRoutes(store, {
      method,
      subPath,
      headers,
      body: req.body,
      scenario,
      now,
    });
    if (publicAuthRes) return publicAuthRes;

    // 7. 会话鉴权、X-CSRF-Token 与管理员 RBAC 守卫
    if (scenario === "session-expired") {
      return store.errorResponse(401, "SESSION_EXPIRED", "登录会话已过期，请重新登录", {
        headers: { "set-cookie": store.clearSessionCookie() },
      });
    }

    const authCtx = resolveSession(store, headers, cookies, now);
    if (!authCtx) {
      return store.errorResponse(401, "SESSION_EXPIRED", "尚未登录或会话已失效", {
        headers: { "set-cookie": store.clearSessionCookie() },
      });
    }

    if (isWrite) {
      const reqCsrf = headers["x-csrf-token"];
      if (!reqCsrf || reqCsrf !== authCtx.session.csrfToken) {
        return store.errorResponse(403, "CSRF_TOKEN_INVALID", "CSRF 校验令牌缺失或已失效");
      }
    }

    if (subPath.startsWith("/admin/") && authCtx.user.role !== "admin") {
      return store.errorResponse(403, "FORBIDDEN", "需要管理员权限才能执行该操作");
    }

    // 8. 按业务域顺序分发受保护路由
    const ctx: AuthenticatedContext = {
      method,
      subPath,
      urlObj,
      headers,
      body: req.body,
      now,
      scenario,
      session: authCtx.session,
      user: authCtx.user,
    };

    return (
      handleProtectedAuthRoutes(store, ctx) ??
      handleWalletAndTenantRoutes(store, ctx) ??
      handleVirtualKeyRoutes(store, ctx) ??
      handleChannelAndPricingRoutes(store, ctx) ??
      handleLogsAndSseRoutes(store, ctx) ??
      store.errorResponse(404, "NOT_FOUND", `未知 API 路由: ${method} ${subPath}`)
    );
  }

  return {
    handleRequest,
    getScenario: () => store.activeScenario,
    setScenario: (s: MockScenario) => {
      store.activeScenario = s;
    },
    reset: store.seedInitialState,
    buildLiveTickFrame: () => buildLiveTickFrame(store),
  };
}
