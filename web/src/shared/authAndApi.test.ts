import { afterEach, describe, expect, it, vi } from "vitest";

import {
  ApiClientError,
  apiRequest,
  getSessionCsrfToken,
  isInvalidCredentialsError,
  isOfflineOrServerError,
  isSessionExpiredError,
  loginWithPassword,
  logoutSession,
  registerSessionExpiredHandler,
  setSessionCsrfToken,
} from "./api";
import { getClockOffsetMs, resetClockOffset } from "./format";
import { parsePollIntervalSec, toRefetchInterval } from "./polling";
import { shouldRetryQuery } from "./queryKeys";
import type { BootstrapResponse } from "./types";

function jsonFetchResponse(status: number, payload: unknown, headers?: Record<string, string>): Response {
  return new Response(JSON.stringify(payload), {
    status,
    headers: {
      "content-type": "application/json",
      ...(headers ?? {}),
    },
  });
}

describe("api.ts / queryKeys.ts / polling.ts — Slice 1 鉴权状态区分、CSRF 同步与白名单重试", () => {
  afterEach(() => {
    setSessionCsrfToken(null);
    registerSessionExpiredHandler(null);
    resetClockOffset();
    vi.restoreAllMocks();
  });

  it("自动从 bootstrap/login 同步 serverNowMs 时钟偏移与 csrfToken，并在受保护写请求注入 X-CSRF-Token", async () => {
    const fakeServerNow = Date.now() + 15_000;
    const bootPayload: BootstrapResponse = {
      serverNowMs: fakeServerNow,
      session: {
        userId: "usr_admin",
        email: "admin@pilot.local",
        displayName: "Pilot Admin",
        role: "admin",
        csrfToken: "csrf_sync_token_99",
      },
      summary: {
        balanceNanoUsd: 10_000_000_000,
        todaySpendNanoUsd: 0,
        todayRequests: 0,
        activeKeysCount: 1,
        healthyChannelsCount: 2,
      },
      availableModels: [],
    };

    const fetchSpy = vi
      .spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(jsonFetchResponse(200, bootPayload))
      .mockResolvedValueOnce(new Response(null, { status: 204 }));

    const res = await apiRequest<BootstrapResponse>("/bootstrap");
    expect(res.session.userId).toBe("usr_admin");
    expect(getSessionCsrfToken()).toBe("csrf_sync_token_99");
    expect(Math.abs(getClockOffsetMs() - 15_000)).toBeLessThan(1_000);

    // 发起受保护写请求并验证 204 零字节安全返回 undefined + 自动附带 x-csrf-token
    const logoutOut = await logoutSession();
    expect(logoutOut).toBeUndefined();
    expect(fetchSpy).toHaveBeenCalledTimes(2);
    const secondInit = fetchSpy.mock.calls[1]?.[1];
    const secondHeaders = (secondInit?.headers ?? {}) as Record<string, string>;
    expect(secondHeaders["x-csrf-token"]).toBe("csrf_sync_token_99");
    expect(getSessionCsrfToken()).toBeNull();
  });

  it("严格区分 401 INVALID_CREDENTIALS（绝不触发全局会话清理）与 401 SESSION_EXPIRED（触发集中收场），5xx/断网保留缓存", async () => {
    const onExpired = vi.fn();
    registerSessionExpiredHandler(onExpired);
    setSessionCsrfToken("csrf_alive_token");

    const fetchSpy = vi.spyOn(globalThis, "fetch");

    // 1. 登录错密 401 INVALID_CREDENTIALS -> 不触发 onExpired
    fetchSpy.mockResolvedValueOnce(
      jsonFetchResponse(401, {
        error: {
          code: "INVALID_CREDENTIALS",
          message: "邮箱或密码不正确",
          requestId: "req_bad_pw",
        },
        serverNowMs: Date.now(),
      }),
    );

    let caughtLoginErr: unknown;
    try {
      await loginWithPassword({ email: "admin@pilot.local", password: "wrong" });
    } catch (e) {
      caughtLoginErr = e;
    }
    expect(isInvalidCredentialsError(caughtLoginErr)).toBe(true);
    expect(isSessionExpiredError(caughtLoginErr)).toBe(false);
    expect(onExpired).not.toHaveBeenCalled();

    // 2. 网关 503 UPSTREAM_ERROR 与网络断连 TypeError -> 不触发 onExpired，不抹除 csrfToken
    fetchSpy.mockResolvedValueOnce(
      jsonFetchResponse(503, {
        error: {
          code: "UPSTREAM_ERROR",
          message: "网关暂不可达",
          requestId: "req_503",
        },
        serverNowMs: Date.now(),
      }),
    );
    await expect(apiRequest("/keys")).rejects.toSatisfy((e: unknown) => isOfflineOrServerError(e));
    expect(onExpired).not.toHaveBeenCalled();
    expect(getSessionCsrfToken()).toBe("csrf_alive_token");

    fetchSpy.mockRejectedValueOnce(new TypeError("Failed to fetch"));
    await expect(apiRequest("/keys")).rejects.toSatisfy((e: unknown) => isOfflineOrServerError(e));
    expect(onExpired).not.toHaveBeenCalled();

    // 3. 受保护接口返回 401 SESSION_EXPIRED -> 立即触发集中收场并清除 csrfToken
    fetchSpy.mockResolvedValueOnce(
      jsonFetchResponse(401, {
        error: {
          code: "SESSION_EXPIRED",
          message: "登录会话已过期",
          requestId: "req_exp",
        },
        serverNowMs: Date.now(),
      }),
    );
    await expect(apiRequest("/bootstrap")).rejects.toSatisfy((e: unknown) => isSessionExpiredError(e));
    expect(onExpired).toHaveBeenCalledTimes(1);
    expect(getSessionCsrfToken()).toBeNull();
  });

  it("shouldRetryQuery 白名单策略与轮询间隔解析符合 L1 规范", () => {
    const abortErr = Object.assign(new Error("Aborted"), { name: "AbortError" });
    expect(shouldRetryQuery(0, abortErr)).toBe(false);

    const err401 = new ApiClientError({ status: 401, code: "SESSION_EXPIRED", message: "expired" });
    const err403 = new ApiClientError({ status: 403, code: "FORBIDDEN", message: "forbidden" });
    const err503 = new ApiClientError({ status: 503, code: "UPSTREAM_ERROR", message: "offline" });
    const err429 = new ApiClientError({ status: 429, code: "RATE_LIMITED", message: "slow down" });

    expect(shouldRetryQuery(0, err401)).toBe(false);
    expect(shouldRetryQuery(0, err403)).toBe(false);
    expect(shouldRetryQuery(0, err503)).toBe(true);
    expect(shouldRetryQuery(1, err503)).toBe(false);
    expect(shouldRetryQuery(0, err429)).toBe(true);
    expect(shouldRetryQuery(0, new TypeError("NetworkError"))).toBe(true);

    expect(parsePollIntervalSec(null)).toBe(15);
    expect(parsePollIntervalSec("0")).toBe(0);
    expect(parsePollIntervalSec("5")).toBe(5);
    expect(parsePollIntervalSec("30")).toBe(30);
    expect(parsePollIntervalSec("999")).toBe(15);
    expect(toRefetchInterval(0)).toBe(false);
    expect(toRefetchInterval(15)).toBe(15_000);
  });

  it("B3: content-length: 0 的非 2xx 空体响应（401/403/502）绝不被静默吞掉，204 仍返回 undefined", async () => {
    const onExpired = vi.fn();
    registerSessionExpiredHandler(onExpired);
    setSessionCsrfToken("csrf_non_empty");

    const fetchSpy = vi.spyOn(globalThis, "fetch");

    // 1. 反代返回空体 502 + content-length: 0 -> 必须抛出 ApiClientError(502)
    fetchSpy.mockResolvedValueOnce(
      new Response("", {
        status: 502,
        headers: { "content-length": "0" },
      }),
    );
    await expect(apiRequest("/keys")).rejects.toMatchObject({
      name: "ApiClientError",
      status: 502,
    });
    expect(onExpired).not.toHaveBeenCalled();

    // 2. 空体 403 + content-length: 0 -> 映射为 FORBIDDEN
    fetchSpy.mockResolvedValueOnce(
      new Response("", {
        status: 403,
        headers: { "content-length": "0" },
      }),
    );
    await expect(apiRequest("/admin/channels")).rejects.toMatchObject({
      name: "ApiClientError",
      status: 403,
      code: "FORBIDDEN",
    });

    // 3. 受保护路径返回空体 401 + content-length: 0 -> 清空 CSRF、触发会话过期收场并 reject SESSION_EXPIRED
    fetchSpy.mockResolvedValueOnce(
      new Response("", {
        status: 401,
        headers: { "content-length": "0" },
      }),
    );
    await expect(apiRequest("/bootstrap")).rejects.toSatisfy((e: unknown) =>
      isSessionExpiredError(e),
    );
    expect(onExpired).toHaveBeenCalledTimes(1);
    expect(getSessionCsrfToken()).toBeNull();

    // 4. 204 No Content + content-length: 0 -> 保持正常 resolve undefined
    fetchSpy.mockResolvedValueOnce(
      new Response(null, {
        status: 204,
        headers: { "content-length": "0" },
      }),
    );
    await expect(apiRequest<void>("/keys/vk_1", { method: "DELETE" })).resolves.toBeUndefined();
  });
});
