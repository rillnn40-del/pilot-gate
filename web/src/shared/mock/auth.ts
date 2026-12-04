/**
 * 认证与首屏合一 Mock 路由（Slice 1：bootstrap / login / register / logout）。
 */

import type { LoginRequest, MockScenario, RegisterRequest } from "../types.ts";
import {
  type AuthenticatedContext,
  buildBootstrapPayload,
  DEFAULT_SESSION_TOKEN,
  empty204,
  jsonResponse,
  type MockHttpResponse,
  type MockStore,
  parseJsonBody,
  type StoredSession,
  type StoredUser,
} from "./state.ts";

export function handlePublicAuthRoutes(
  store: MockStore,
  params: {
    method: string;
    subPath: string;
    headers: Record<string, string>;
    body: string | undefined;
    scenario: MockScenario;
    now: number;
  },
): MockHttpResponse | null {
  const { method, subPath, headers, body, scenario, now } = params;

  if (subPath === "/auth/login" && method === "POST") {
    const payload = parseJsonBody<LoginRequest>(body);
    const email = payload?.email?.trim().toLowerCase() ?? "";
    const password = payload?.password ?? "";
    if (!email || !password) {
      return store.errorResponse(400, "VALIDATION_FAILED", "请输入邮箱和密码", {
        fields: {
          ...(!email ? { email: "邮箱不能为空" } : {}),
          ...(!password ? { password: "密码不能为空" } : {}),
        },
      });
    }

    const clientIp = headers["x-forwarded-for"] ?? "127.0.0.1";
    const failures = store.loginFailuresByIp.get(clientIp) ?? 0;
    if (failures >= 8) {
      return store.errorResponse(429, "RATE_LIMITED", "登录尝试次数过多，请稍后再试", {
        headers: { "retry-after": "30" },
      });
    }

    const user = store.users.find((u) => u.email.toLowerCase() === email);
    if (!user || user.password !== password) {
      store.loginFailuresByIp.set(clientIp, failures + 1);
      return store.errorResponse(401, "INVALID_CREDENTIALS", "邮箱或密码不正确");
    }
    if (user.status !== "active") {
      return store.errorResponse(403, "FORBIDDEN", "该账号已被管理员停用");
    }

    store.loginFailuresByIp.delete(clientIp);
    const token = store.nextId("sess");
    const csrfToken = store.nextId("csrf");
    const sess: StoredSession = {
      token,
      userId: user.id,
      csrfToken,
      expiresAtMs: now + 7 * 86_400_000,
    };
    store.sessions.set(token, sess);
    return jsonResponse(200, buildBootstrapPayload(store, user, sess, scenario, now), {
      "set-cookie": store.buildSessionCookie(token),
    });
  }

  if (subPath === "/auth/register" && method === "POST") {
    const payload = parseJsonBody<RegisterRequest>(body);
    const email = payload?.email?.trim().toLowerCase() ?? "";
    const displayName = payload?.displayName?.trim() ?? "";
    const password = payload?.password ?? "";
    const code = payload?.inviteCode?.trim() ?? "";

    if (!email || !displayName || password.length < 8 || !code) {
      return store.errorResponse(400, "VALIDATION_FAILED", "请完整填写注册信息（密码至少 8 位）");
    }

    if (store.users.some((u) => u.email.toLowerCase() === email)) {
      return store.errorResponse(409, "CONFLICT_ALREADY_USED", "该邮箱已被注册", {
        fields: { email: "该邮箱已存在" },
      });
    }

    const invite = store.inviteCodes.find((ic) => ic.code === code);
    if (!invite || (invite.expiresAtMs !== null && invite.expiresAtMs <= now)) {
      return store.errorResponse(400, "CODE_INVALID", "邀请码无效或已过期", {
        fields: { inviteCode: "邀请码无效或已过期" },
      });
    }
    if (invite.usedBy !== null) {
      return store.errorResponse(400, "CODE_INVALID", "邀请码无效或已被核销", {
        fields: { inviteCode: "邀请码无效或已被核销" },
      });
    }

    const newUser: StoredUser = {
      id: store.nextId("usr"),
      email,
      displayName,
      password,
      role: "user",
      status: "active",
      balanceNanoUsd: 0,
      createdAtMs: now,
      updatedAtMs: now,
    };
    store.users.push(newUser);
    invite.usedBy = newUser.id;
    invite.usedAtMs = now;

    const token = store.nextId("sess");
    const csrfToken = store.nextId("csrf");
    const sess: StoredSession = {
      token,
      userId: newUser.id,
      csrfToken,
      expiresAtMs: now + 7 * 86_400_000,
    };
    store.sessions.set(token, sess);
    return jsonResponse(201, buildBootstrapPayload(store, newUser, sess, scenario, now), {
      "set-cookie": store.buildSessionCookie(token),
    });
  }

  return null;
}

export function handleProtectedAuthRoutes(
  store: MockStore,
  ctx: AuthenticatedContext,
): MockHttpResponse | null {
  const { method, subPath, user, session, scenario, now } = ctx;

  if (subPath === "/bootstrap" && method === "GET") {
    return jsonResponse(200, buildBootstrapPayload(store, user, session, scenario, now));
  }

  if (subPath === "/auth/logout" && method === "POST") {
    if (session.token !== DEFAULT_SESSION_TOKEN) {
      store.sessions.delete(session.token);
    }
    return empty204({ "set-cookie": store.clearSessionCookie() });
  }

  return null;
}
