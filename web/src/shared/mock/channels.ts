/**
 * 上游渠道、号池、SSRF 拦截与模型单价目录 Mock 路由（Slice 4：admin/channels & admin/pricings）。
 */

import type {
  AddChannelKeyRequest,
  ChannelDto,
  ChannelKeyDto,
  CreateChannelRequest,
  ListChannelsResponse,
  ListPricingsResponse,
  ModelPricingDto,
  TestChannelRequest,
  TestChannelResponse,
  UpdateChannelKeyRequest,
  UpdateChannelRequest,
  UpsertPricingRequest,
} from "../types.ts";
import {
  type AuthenticatedContext,
  empty204,
  jsonResponse,
  maskSecret,
  type MockHttpResponse,
  type MockStore,
  parseJsonBody,
  safeDecodeSegment,
} from "./state.ts";

/**
 * SSRF 上游 URL 校验（对齐 ARCHITECTURE.md 与 AGENTS.md 硬不变量 #5）：
 * 仅允许 http/https 公网域名与开发测试态 mock://，拦截回环、RFC1918 私网与链路本地元数据地址。
 */
export function validateUpstreamUrl(
  rawUrl: string,
  allowPrivate = false,
): { ok: true } | { ok: false; reason: string } {
  const trimmed = rawUrl.trim();
  if (trimmed.startsWith("mock://")) {
    return trimmed.length > 7 ? { ok: true } : { ok: false, reason: "mock:// 上游地址缺少标识名" };
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, reason: "上游 URL 格式无效" };
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    return { ok: false, reason: "仅允许 http:// 或 https:// 协议" };
  }

  const host = parsed.hostname.toLowerCase().replace(/^\[|\]$/g, "");
  if (host === "169.254.169.254" || host.startsWith("169.254.")) {
    return { ok: false, reason: "禁止访问云实例元数据链路本地地址 (169.254.0.0/16)" };
  }
  if (allowPrivate) return { ok: true };

  if (
    host === "localhost" ||
    host === "0.0.0.0" ||
    host === "::1" ||
    host === "0:0:0:0:0:0:0:1" ||
    host.startsWith("127.") ||
    host.endsWith(".localhost")
  ) {
    return { ok: false, reason: "默认拦截回环地址，局域网模型需显式启用 --allow-private-upstream" };
  }

  const ipv4Match = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(host);
  if (ipv4Match) {
    const a = Number(ipv4Match[1]);
    const b = Number(ipv4Match[2]);
    if (
      a === 10 ||
      a === 0 ||
      (a === 172 && b >= 16 && b <= 31) ||
      (a === 192 && b === 168) ||
      (a === 100 && b >= 64 && b <= 127)
    ) {
      return { ok: false, reason: "默认拦截内网私有网段地址" };
    }
  }

  if (host.startsWith("fc") || host.startsWith("fd") || host.startsWith("fe80:")) {
    return { ok: false, reason: "默认拦截 IPv6 内网与链路本地地址" };
  }

  return { ok: true };
}

export function handleChannelAndPricingRoutes(
  store: MockStore,
  ctx: AuthenticatedContext,
): MockHttpResponse | null {
  const { method, subPath, body, scenario, now } = ctx;

  if (subPath === "/admin/channels" && method === "GET") {
    const list = scenario === "empty" ? [] : store.channels;
    const res: ListChannelsResponse = { serverNowMs: now, channels: list };
    return jsonResponse(200, res);
  }

  if (subPath === "/admin/channels" && method === "POST") {
    const payload = parseJsonBody<CreateChannelRequest>(body);
    const name = payload?.name?.trim() ?? "";
    const baseUrl = payload?.baseUrl?.trim() ?? "";
    if (!name || !baseUrl) {
      return store.errorResponse(400, "VALIDATION_FAILED", "渠道名称与上游 Base URL 不能为空");
    }
    const ssrf = validateUpstreamUrl(baseUrl);
    if (!ssrf.ok) {
      return store.errorResponse(400, "SSRF_BLOCKED", ssrf.reason, { fields: { baseUrl: ssrf.reason } });
    }
    const initialKeys: ChannelKeyDto[] = (payload?.initialKeys ?? []).map((ik) => ({
      id: store.nextId("chk"),
      label: ik.label.trim() || "默认凭证",
      keyMask: maskSecret(ik.secret),
      hasSecret: true,
      enabled: true,
      cooldownUntilMs: null,
      consecutiveFailures: 0,
      lastError: null,
      lastUsedAtMs: null,
      createdAtMs: now,
    }));
    const newChannel: ChannelDto = {
      id: store.nextId("ch"),
      name,
      baseUrl,
      upstreamProtocol: payload?.upstreamProtocol === "anthropic" ? "anthropic" : "openai",
      useOutboundProxy: payload?.useOutboundProxy ?? true,
      priority: payload?.priority ?? 1,
      weight: payload?.weight ?? 100,
      enabled: payload?.enabled ?? true,
      injectIncludeUsage: payload?.injectIncludeUsage ?? true,
      modelMap: payload?.modelMap ? { ...payload.modelMap } : {},
      timeoutMs: payload?.timeoutMs ?? 30_000,
      version: 1,
      keys: initialKeys,
      createdAtMs: now,
      updatedAtMs: now,
    };
    store.channels.push(newChannel);
    return jsonResponse(201, { serverNowMs: now, channel: newChannel });
  }

  const channelMatch = /^\/admin\/channels\/([^/]+)$/.exec(subPath);
  if (channelMatch) {
    const chIdx = store.channels.findIndex((c) => c.id === channelMatch[1]);
    const ch = chIdx >= 0 ? store.channels[chIdx] : undefined;
    if (!ch) return store.errorResponse(404, "NOT_FOUND", "上游渠道不存在");

    if (method === "PATCH") {
      const payload = parseJsonBody<UpdateChannelRequest>(body);
      if (!payload || typeof payload.expectedVersion !== "number") {
        return store.errorResponse(400, "VALIDATION_FAILED", "缺少 expectedVersion");
      }
      if (payload.expectedVersion !== ch.version) {
        return store.errorResponse(412, "CONFLICT_STALE_VERSION", "渠道配置已被其他会话更新，请刷新后比对修改");
      }
      if (payload.baseUrl !== undefined) {
        const ssrf = validateUpstreamUrl(payload.baseUrl);
        if (!ssrf.ok) {
          return store.errorResponse(400, "SSRF_BLOCKED", ssrf.reason, { fields: { baseUrl: ssrf.reason } });
        }
        ch.baseUrl = payload.baseUrl.trim();
      }
      if (payload.name !== undefined) ch.name = payload.name.trim() || ch.name;
      if (payload.upstreamProtocol !== undefined) {
        ch.upstreamProtocol = payload.upstreamProtocol === "anthropic" ? "anthropic" : "openai";
      }
      if (payload.useOutboundProxy !== undefined) {
        ch.useOutboundProxy = payload.useOutboundProxy;
      }
      if (payload.priority !== undefined) ch.priority = payload.priority;
      if (payload.weight !== undefined) ch.weight = payload.weight;
      if (payload.enabled !== undefined) ch.enabled = payload.enabled;
      if (payload.injectIncludeUsage !== undefined) ch.injectIncludeUsage = payload.injectIncludeUsage;
      if (payload.modelMap !== undefined) ch.modelMap = { ...payload.modelMap };
      if (payload.timeoutMs !== undefined) ch.timeoutMs = payload.timeoutMs;
      ch.version += 1;
      ch.updatedAtMs = now;
      return jsonResponse(200, { serverNowMs: now, channel: ch });
    }

    if (method === "DELETE") {
      store.channels.splice(chIdx, 1);
      return empty204();
    }
  }

  const testChannelMatch = /^\/admin\/channels\/([^/]+)\/test$/.exec(subPath);
  if (testChannelMatch && method === "POST") {
    const ch = store.channels.find((c) => c.id === safeDecodeSegment(testChannelMatch[1] ?? ""));
    if (!ch) return store.errorResponse(404, "NOT_FOUND", "上游渠道不存在");

    const payload = parseJsonBody<TestChannelRequest>(body);
    const requestedKeyId = payload?.keyId?.trim();
    const targetKey = requestedKeyId
      ? ch.keys.find((k) => k.id === requestedKeyId && k.enabled)
      : ch.keys.find((k) => k.enabled);
    if (!targetKey) {
      return store.errorResponse(400, "VALIDATION_FAILED", "该渠道暂无启用中的号池密钥可供探测");
    }

    const ssrf = validateUpstreamUrl(ch.baseUrl);
    if (!ssrf.ok) {
      return store.errorResponse(400, "SSRF_BLOCKED", ssrf.reason, { fields: { baseUrl: ssrf.reason } });
    }

    let missingV1 = false;
    if (ch.upstreamProtocol === "openai" && !ch.baseUrl.startsWith("mock://")) {
      try {
        const u = new URL(ch.baseUrl);
        if (u.pathname === "" || u.pathname === "/") {
          missingV1 = true;
        }
      } catch {
        missingV1 = false;
      }
    }

    if (missingV1) {
      const failRes: TestChannelResponse = {
        serverNowMs: now,
        ok: false,
        statusCode: 404,
        latencyMs: 42,
        testedKeyMask: targetKey.keyMask,
        message: "上游返回 HTTP 404（请检查 OpenAI 兼容 Base URL 是否漏填 /v1）",
        discoveredModels: [],
      };
      return jsonResponse(200, failRes);
    }

    const mappedModels = Object.values(ch.modelMap);
    const defaultDiscovered =
      ch.upstreamProtocol === "anthropic"
        ? ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"]
        : ["gpt-6.2-astra", "gpt-6.2-sol", "deepseek-v4-pro", "deepseek-v4-flash"];
    const discoveredModels = Array.from(
      new Set([...mappedModels, ...defaultDiscovered]),
    ).slice(0, 100);

    const okRes: TestChannelResponse = {
      serverNowMs: now,
      ok: true,
      statusCode: 200,
      latencyMs: ch.baseUrl.startsWith("mock://") ? 6 : 58,
      testedKeyMask: targetKey.keyMask,
      message: `连接成功，发现 ${discoveredModels.length} 个可用模型`,
      discoveredModels,
    };
    return jsonResponse(200, okRes);
  }

  const addChKeyMatch = /^\/admin\/channels\/([^/]+)\/keys$/.exec(subPath);
  if (addChKeyMatch && method === "POST") {
    const ch = store.channels.find((c) => c.id === addChKeyMatch[1]);
    if (!ch) return store.errorResponse(404, "NOT_FOUND", "上游渠道不存在");
    const payload = parseJsonBody<AddChannelKeyRequest>(body);
    if (!payload?.secret?.trim()) {
      return store.errorResponse(400, "VALIDATION_FAILED", "上游密钥不能为空");
    }
    const createdKey: ChannelKeyDto = {
      id: store.nextId("chk"),
      label: payload.label?.trim() || "号池密钥",
      keyMask: maskSecret(payload.secret),
      hasSecret: true,
      enabled: true,
      cooldownUntilMs: null,
      consecutiveFailures: 0,
      lastError: null,
      lastUsedAtMs: null,
      createdAtMs: now,
    };
    ch.keys.push(createdKey);
    ch.updatedAtMs = now;
    return jsonResponse(201, { serverNowMs: now, key: createdKey });
  }

  const clearCooldownMatch = /^\/admin\/channels\/([^/]+)\/keys\/([^/]+)\/clear-cooldown$/.exec(subPath);
  if (clearCooldownMatch && method === "POST") {
    const ch = store.channels.find((c) => c.id === clearCooldownMatch[1]);
    const key = ch?.keys.find((k) => k.id === clearCooldownMatch[2]);
    if (!ch || !key) return store.errorResponse(404, "NOT_FOUND", "渠道或密钥不存在");
    key.cooldownUntilMs = null;
    key.consecutiveFailures = 0;
    key.lastError = null;
    ch.updatedAtMs = now;
    return jsonResponse(200, { serverNowMs: now, key });
  }

  const chKeyMatch = /^\/admin\/channels\/([^/]+)\/keys\/([^/]+)$/.exec(subPath);
  if (chKeyMatch) {
    const ch = store.channels.find((c) => c.id === chKeyMatch[1]);
    const kIdx = ch ? ch.keys.findIndex((k) => k.id === chKeyMatch[2]) : -1;
    const key = ch && kIdx >= 0 ? ch.keys[kIdx] : undefined;
    if (!ch || !key) return store.errorResponse(404, "NOT_FOUND", "渠道密钥不存在");

    if (method === "PATCH") {
      const payload = parseJsonBody<UpdateChannelKeyRequest>(body);
      if (payload?.enabled !== undefined) key.enabled = payload.enabled;
      if (payload?.label !== undefined) key.label = payload.label.trim() || key.label;
      if (payload?.secret && payload.secret.trim().length > 0) {
        key.keyMask = maskSecret(payload.secret);
      }
      ch.updatedAtMs = now;
      return jsonResponse(200, { serverNowMs: now, key });
    }
    if (method === "DELETE") {
      ch.keys.splice(kIdx, 1);
      ch.updatedAtMs = now;
      return empty204();
    }
  }

  if (subPath === "/admin/pricings" && method === "GET") {
    const res: ListPricingsResponse = { serverNowMs: now, pricings: [...store.pricings] };
    return jsonResponse(200, res);
  }

  const pricingMatch = /^\/admin\/pricings\/([^/]+)$/.exec(subPath);
  if (pricingMatch) {
    const modelId = safeDecodeSegment(pricingMatch[1] ?? "");
    if (modelId === null || modelId.trim() === "") {
      return store.errorResponse(400, "VALIDATION_FAILED", "模型标识路径参数编码不合法");
    }
    if (method === "PUT") {
      const payload = parseJsonBody<UpsertPricingRequest>(body);
      if (
        !payload ||
        payload.inputNanoPer1m < 0 ||
        payload.outputNanoPer1m < 0 ||
        (payload.cachedInputNanoPer1m !== undefined &&
          payload.cachedInputNanoPer1m !== null &&
          (!Number.isFinite(payload.cachedInputNanoPer1m) || payload.cachedInputNanoPer1m < 0)) ||
        !payload.displayName?.trim()
      ) {
        return store.errorResponse(400, "VALIDATION_FAILED", "模型定价参数不合法");
      }
      const cachedInputNanoPer1m =
        payload.cachedInputNanoPer1m !== undefined && payload.cachedInputNanoPer1m !== null
          ? Math.trunc(payload.cachedInputNanoPer1m)
          : null;
      const existing = store.pricings.find((p) => p.modelId === modelId);
      if (existing) {
        existing.displayName = payload.displayName.trim();
        existing.inputNanoPer1m = Math.trunc(payload.inputNanoPer1m);
        existing.cachedInputNanoPer1m = cachedInputNanoPer1m;
        existing.outputNanoPer1m = Math.trunc(payload.outputNanoPer1m);
        existing.enabled = payload.enabled;
        existing.updatedAtMs = now;
        return jsonResponse(200, { serverNowMs: now, pricing: existing });
      }
      const created: ModelPricingDto = {
        modelId,
        displayName: payload.displayName.trim(),
        inputNanoPer1m: Math.trunc(payload.inputNanoPer1m),
        cachedInputNanoPer1m,
        outputNanoPer1m: Math.trunc(payload.outputNanoPer1m),
        enabled: payload.enabled,
        updatedAtMs: now,
      };
      store.pricings.push(created);
      return jsonResponse(200, { serverNowMs: now, pricing: created });
    }

    if (method === "DELETE") {
      const idx = store.pricings.findIndex((p) => p.modelId === modelId);
      if (idx < 0) return store.errorResponse(404, "NOT_FOUND", "模型定价不存在");
      store.pricings.splice(idx, 1);
      return empty204();
    }
  }

  return null;
}
