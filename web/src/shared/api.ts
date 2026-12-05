import { recordServerNowMs, resolveAdminBasePath } from "./format";
import type {
  ApiErrorCode,
  ApiErrorEnvelope,
  BootstrapResponse,
  ChangePasswordRequest,
  ChangePasswordResponse,
  LoginRequest,
  MockScenario,
  RegisterRequest,
} from "./types";

let currentCsrfToken: string | null = null;
let sessionExpiredHandler: (() => void) | null = null;
const sessionClearedListeners = new Set<() => void>();

export function setSessionCsrfToken(token: string | null): void {
  currentCsrfToken = token;
}

export function getSessionCsrfToken(): string | null {
  return currentCsrfToken;
}

export function registerSessionClearedListener(listener: () => void): () => void {
  sessionClearedListeners.add(listener);
  return () => {
    sessionClearedListeners.delete(listener);
  };
}

export function notifySessionCleared(): void {
  for (const listener of sessionClearedListeners) {
    try {
      listener();
    } catch {
      /* isolate listener failure */
    }
  }
}

export function triggerSessionExpired(): void {
  setSessionCsrfToken(null);
  notifySessionCleared();
  sessionExpiredHandler?.();
}

/**
 * 注册会话失效（401 SESSION_EXPIRED）集中收场回调（由常驻壳层唯一绑定）。
 * 仅在受保护接口明确返回 401 SESSION_EXPIRED 时触发；
 * 登录错密（401 INVALID_CREDENTIALS）、越权（403）及断网/5xx 绝不触发。
 */
export function registerSessionExpiredHandler(handler: (() => void) | null): () => void {
  sessionExpiredHandler = handler;
  return () => {
    if (sessionExpiredHandler === handler) {
      sessionExpiredHandler = null;
    }
  };
}

export class ApiClientError extends Error {
  public readonly status: number;
  public readonly code: ApiErrorCode;
  public readonly requestId: string;
  public readonly fields: Record<string, string> | undefined;
  public readonly retryAfterSec: number | undefined;

  constructor(params: {
    status: number;
    code: ApiErrorCode;
    message: string;
    requestId?: string;
    fields?: Record<string, string>;
    retryAfterSec?: number;
  }) {
    super(params.message);
    this.name = "ApiClientError";
    this.status = params.status;
    this.code = params.code;
    this.requestId = params.requestId ?? "";
    this.fields = params.fields;
    this.retryAfterSec = params.retryAfterSec;
  }
}

export function isSessionExpiredError(error: unknown): error is ApiClientError {
  return error instanceof ApiClientError && error.status === 401 && error.code === "SESSION_EXPIRED";
}

export function isInvalidCredentialsError(error: unknown): error is ApiClientError {
  return (
    error instanceof ApiClientError && error.status === 401 && error.code === "INVALID_CREDENTIALS"
  );
}

export function isForbiddenError(error: unknown): error is ApiClientError {
  return error instanceof ApiClientError && error.status === 403;
}

export function isOfflineOrServerError(error: unknown): boolean {
  if (error instanceof ApiClientError) {
    return error.status >= 500 || error.status === 408;
  }
  if (error && typeof error === "object" && "name" in error) {
    if ((error as { name?: string }).name === "AbortError") {
      return false;
    }
  }
  return error instanceof Error;
}

export function getApiBaseUrl(): string {
  return `${resolveAdminBasePath()}/api`;
}

export function getDataPlaneBaseUrl(origin?: string): string {
  const baseOrigin =
    origin ?? (typeof window !== "undefined" ? window.location.origin : "http://127.0.0.1:3000");
  return `${baseOrigin.replace(/\/+$/, "")}/v1`;
}

/**
 * Anthropic / Claude 原生 SDK 与 Claude Code 接入基地址（不含 `/v1`，客户端会自动拼接 `/v1/messages`）。
 */
export function getAnthropicBaseUrl(origin?: string): string {
  const baseOrigin =
    origin ?? (typeof window !== "undefined" ? window.location.origin : "http://127.0.0.1:3000");
  return baseOrigin.replace(/\/+$/, "");
}

export interface ApiRequestOptions {
  method?: "GET" | "POST" | "PUT" | "PATCH" | "DELETE";
  body?: unknown;
  headers?: Record<string, string>;
  signal?: AbortSignal;
}

function isPublicAuthPath(normalizedPath: string): boolean {
  return normalizedPath === "/auth/login" || normalizedPath === "/auth/register";
}

function fallbackErrorCodeForStatus(status: number): ApiErrorCode {
  if (status === 401) return "SESSION_EXPIRED";
  if (status === 403) return "FORBIDDEN";
  if (status === 404) return "NOT_FOUND";
  if (status === 429) return "RATE_LIMITED";
  if (status === 502 || status === 503 || status === 504) return "UPSTREAM_ERROR";
  return "INTERNAL_ERROR";
}

function extractCsrfTokenIfPresent(parsed: unknown): string | null {
  if (!parsed || typeof parsed !== "object" || !("session" in parsed)) {
    return null;
  }
  const session = (parsed as { session?: unknown }).session;
  if (!session || typeof session !== "object" || !("csrfToken" in session)) {
    return null;
  }
  const token = (session as { csrfToken?: unknown }).csrfToken;
  return typeof token === "string" && token.length > 0 ? token : null;
}

/**
 * 管控面统一 HTTP 客户端封装：
 * - 业务代码内零 `if (isMock)` 分支，开发期走同源 Vite configureServer 中间件，生产期走同源 Rust Axum；
 * - 自动从响应（含错误信封）同步服务端时钟偏移 `recordServerNowMs` 与会话 `csrfToken`；
 * - 受保护写操作自动注入 `X-CSRF-Token`，`204/205` 空体安全返回 `undefined`；
 * - 精确区分 `401 INVALID_CREDENTIALS`（原地提示）与 `401 SESSION_EXPIRED`（集中收场）。
 */
export async function apiRequest<T>(path: string, options?: ApiRequestOptions): Promise<T> {
  const method = options?.method ?? "GET";
  const normalizedPath = path.startsWith("/") ? path : `/${path}`;
  const url = `${getApiBaseUrl()}${normalizedPath}`;
  const publicAuth = isPublicAuthPath(normalizedPath);

  const headers: Record<string, string> = {
    accept: "application/json",
    ...(options?.headers ?? {}),
  };

  if (options?.body !== undefined) {
    headers["content-type"] = "application/json";
  }

  const isWrite = method === "POST" || method === "PUT" || method === "PATCH" || method === "DELETE";
  if (isWrite && !publicAuth && currentCsrfToken && !headers["x-csrf-token"]) {
    headers["x-csrf-token"] = currentCsrfToken;
  }

  const response = await fetch(url, {
    method,
    credentials: "same-origin",
    headers,
    body: options?.body !== undefined ? JSON.stringify(options.body) : undefined,
    signal: options?.signal,
  });

  if (
    response.ok &&
    (response.status === 204 ||
      response.status === 205 ||
      response.headers.get("content-length") === "0")
  ) {
    return undefined as T;
  }

  const rawText = await response.text();
  let parsed: unknown = null;
  if (rawText.length > 0) {
    try {
      parsed = JSON.parse(rawText) as unknown;
    } catch {
      parsed = null;
    }
  }

  if (parsed && typeof parsed === "object" && "serverNowMs" in parsed) {
    const serverNowMs = (parsed as { serverNowMs?: unknown }).serverNowMs;
    if (typeof serverNowMs === "number") {
      recordServerNowMs(serverNowMs);
    }
  }

  if (!response.ok) {
    const retryHeader = response.headers.get("retry-after");
    const retryAfterSec = retryHeader ? Number.parseInt(retryHeader, 10) : undefined;

    let clientError: ApiClientError;
    if (parsed && typeof parsed === "object" && "error" in parsed) {
      const env = parsed as ApiErrorEnvelope;
      clientError = new ApiClientError({
        status: response.status,
        code: env.error.code,
        message: env.error.message,
        requestId: env.error.requestId,
        fields: env.error.fields,
        retryAfterSec: Number.isFinite(retryAfterSec) ? retryAfterSec : undefined,
      });
    } else {
      clientError = new ApiClientError({
        status: response.status,
        code: fallbackErrorCodeForStatus(response.status),
        message: `请求失败 (${response.status})`,
        retryAfterSec: Number.isFinite(retryAfterSec) ? retryAfterSec : undefined,
      });
    }

    if (!publicAuth && clientError.status === 401 && clientError.code === "SESSION_EXPIRED") {
      triggerSessionExpired();
    }

    throw clientError;
  }

  const nextCsrf = extractCsrfTokenIfPresent(parsed);
  if (nextCsrf) {
    setSessionCsrfToken(nextCsrf);
  }

  return parsed as T;
}

/* ---------- Slice 1 认证与首屏合一契约方法 ---------- */

export function fetchBootstrap(signal?: AbortSignal): Promise<BootstrapResponse> {
  return apiRequest<BootstrapResponse>("/bootstrap", { signal });
}

export function loginWithPassword(payload: LoginRequest): Promise<BootstrapResponse> {
  return apiRequest<BootstrapResponse>("/auth/login", {
    method: "POST",
    body: payload,
  });
}

export function registerWithInvite(payload: RegisterRequest): Promise<BootstrapResponse> {
  return apiRequest<BootstrapResponse>("/auth/register", {
    method: "POST",
    body: payload,
  });
}

export function changeOwnPassword(payload: ChangePasswordRequest): Promise<ChangePasswordResponse> {
  return apiRequest<ChangePasswordResponse>("/auth/password", {
    method: "POST",
    body: payload,
  });
}

export async function logoutSession(): Promise<void> {
  try {
    await apiRequest<void>("/auth/logout", { method: "POST" });
  } finally {
    setSessionCsrfToken(null);
    notifySessionCleared();
  }
}

/* ---------- 开发态有状态 Mock 场景控制（仅 DEV 控件引用） ---------- */

export interface MockScenarioResponse {
  scenario: MockScenario;
  serverNowMs: number;
}

export function fetchMockScenario(signal?: AbortSignal): Promise<MockScenarioResponse> {
  return apiRequest<MockScenarioResponse>("/__mock/scenario", { signal });
}

export function switchMockScenario(scenario: MockScenario): Promise<MockScenarioResponse> {
  return apiRequest<MockScenarioResponse>("/__mock/scenario", {
    method: "POST",
    body: { scenario },
  });
}
