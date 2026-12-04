/**
 * 虚拟子 Key 生命周期 Mock 路由（Slice 3：单次明文返回、412 乐观锁保护与 204 零字节吊销）。
 */

import type {
  CreateKeyRequest,
  CreateKeyResponse,
  ListKeysResponse,
  UpdateKeyRequest,
  UpdateKeyResponse,
} from "../types.ts";
import {
  type AuthenticatedContext,
  buildDenseVirtualKeys,
  empty204,
  jsonResponse,
  maskSecret,
  type MockHttpResponse,
  type MockStore,
  parseJsonBody,
  type StoredVirtualKey,
  stripStoredKey,
} from "./state.ts";

export function handleVirtualKeyRoutes(
  store: MockStore,
  ctx: AuthenticatedContext,
): MockHttpResponse | null {
  const { method, subPath, body, user, scenario, now } = ctx;

  if (subPath === "/keys" && method === "GET") {
    const keys =
      scenario === "empty"
        ? []
        : scenario === "dense"
          ? buildDenseVirtualKeys(store, user.id, now)
          : store.virtualKeys.filter((k) => k.userId === user.id).map(stripStoredKey);
    const res: ListKeysResponse = { serverNowMs: now, keys };
    return jsonResponse(200, res);
  }

  if (subPath === "/keys" && method === "POST") {
    const payload = parseJsonBody<CreateKeyRequest>(body);
    const name = payload?.name?.trim() ?? "";
    const rpm = payload?.rpmLimit ?? 60;
    if (!name || !Number.isInteger(rpm) || rpm < 1 || rpm > 10_000) {
      return store.errorResponse(400, "VALIDATION_FAILED", "Key 名称不能为空且 RPM 必须在 1 到 10000 之间", {
        fields: {
          ...(!name ? { name: "请输入名称" } : {}),
          ...(rpm < 1 || rpm > 10_000 ? { rpmLimit: "必须在 1 到 10000 之间" } : {}),
        },
      });
    }

    const tokenSuffix = `${store.nextId("kp").replace("_", "")}9a8b7c6d5e4f`;
    const rawKey = `sk-pilot-${tokenSuffix}`;
    const newKey: StoredVirtualKey = {
      id: store.nextId("vk"),
      userId: user.id,
      name,
      rawKey,
      keyMask: maskSecret(rawKey, "sk-pilot-"),
      enabled: true,
      rpmLimit: rpm,
      quotaLimitNanoUsd: payload?.quotaLimitNanoUsd ?? null,
      quotaUsedNanoUsd: 0,
      allowedModels: Array.isArray(payload?.allowedModels) ? [...payload.allowedModels] : [],
      expiresAtMs: payload?.expiresAtMs ?? null,
      version: 1,
      lastUsedAtMs: null,
      createdAtMs: now,
      updatedAtMs: now,
    };
    store.virtualKeys.unshift(newKey);

    const res: CreateKeyResponse = {
      serverNowMs: now,
      key: stripStoredKey(newKey),
      plaintextKey: rawKey,
    };
    return jsonResponse(201, res);
  }

  const keyIdMatch = /^\/keys\/([^/]+)$/.exec(subPath);
  if (keyIdMatch) {
    const targetKeyId = keyIdMatch[1];
    const keyIdx = store.virtualKeys.findIndex((k) => k.id === targetKeyId);
    const storedKey = keyIdx >= 0 ? store.virtualKeys[keyIdx] : undefined;
    if (!storedKey) return store.errorResponse(404, "NOT_FOUND", "虚拟子 Key 不存在");
    if (storedKey.userId !== user.id) {
      return store.errorResponse(403, "FORBIDDEN", "无权操作其他租户的虚拟子 Key");
    }

    if (method === "PATCH") {
      const payload = parseJsonBody<UpdateKeyRequest>(body);
      if (!payload || typeof payload.expectedVersion !== "number") {
        return store.errorResponse(400, "VALIDATION_FAILED", "缺少乐观锁版本号 expectedVersion");
      }
      if (payload.expectedVersion !== storedKey.version) {
        return store.errorResponse(412, "CONFLICT_STALE_VERSION", "配置已被其他会话更新，请刷新后比对修改");
      }
      if (payload.rpmLimit !== undefined && (payload.rpmLimit < 1 || payload.rpmLimit > 10_000)) {
        return store.errorResponse(400, "VALIDATION_FAILED", "RPM 限流值不合法", {
          fields: { rpmLimit: "必须在 1 到 10000 之间" },
        });
      }

      if (payload.name !== undefined) storedKey.name = payload.name.trim() || storedKey.name;
      if (payload.enabled !== undefined) storedKey.enabled = payload.enabled;
      if (payload.rpmLimit !== undefined) storedKey.rpmLimit = payload.rpmLimit;
      if (payload.quotaLimitNanoUsd !== undefined) storedKey.quotaLimitNanoUsd = payload.quotaLimitNanoUsd;
      if (payload.allowedModels !== undefined) storedKey.allowedModels = [...payload.allowedModels];
      if (payload.expiresAtMs !== undefined) storedKey.expiresAtMs = payload.expiresAtMs;
      storedKey.version += 1;
      storedKey.updatedAtMs = now;

      const res: UpdateKeyResponse = {
        serverNowMs: now,
        key: stripStoredKey(storedKey),
      };
      return jsonResponse(200, res);
    }

    if (method === "DELETE") {
      store.virtualKeys.splice(keyIdx, 1);
      return empty204();
    }
  }

  return null;
}
