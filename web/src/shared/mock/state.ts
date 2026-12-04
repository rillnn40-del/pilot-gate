/**
 * 有状态开发 Mock 共享内存状态、确定性种子、6 类界面态构造器与安全信封辅助函数。
 */

import type {
  ApiErrorCode,
  ApiErrorEnvelope,
  AvailableModelDto,
  BootstrapResponse,
  ChannelDto,
  InviteCodeDto,
  LedgerEntryDto,
  MockScenario,
  ModelPricingDto,
  RedemptionCodeDto,
  UsageLogDto,
  UserRole,
  UserStatus,
  VirtualKeyDto,
} from "../types.ts";

export interface MockHttpRequest {
  method: string;
  url: string;
  headers?: Record<string, string | undefined>;
  body?: string;
}

export interface MockHttpResponse {
  status: number;
  headers: Record<string, string>;
  body: string;
  isSse?: boolean;
  sseFrames?: string[];
}

export interface SseParsedFrame {
  event: string;
  data: string;
}

export interface MockEngineOptions {
  adminPath?: string;
  /** 开发态默认免手动登录即注入默认管理员会话，便于直接预览与契约测试；传 false 可测未登录态。 */
  autoLoginDefault?: boolean;
  now?: () => number;
}

export interface MockEngine {
  handleRequest: (req: MockHttpRequest) => Promise<MockHttpResponse>;
  getScenario: () => MockScenario;
  setScenario: (scenario: MockScenario) => void;
  reset: () => void;
  buildLiveTickFrame: () => string;
}

export interface StoredUser {
  id: string;
  email: string;
  displayName: string;
  password: string;
  role: UserRole;
  status: UserStatus;
  balanceNanoUsd: number;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface StoredSession {
  token: string;
  userId: string;
  csrfToken: string;
  expiresAtMs: number;
}

export interface StoredVirtualKey extends VirtualKeyDto {
  userId: string;
  rawKey: string;
}

export interface AuthenticatedContext {
  method: string;
  subPath: string;
  urlObj: URL;
  headers: Record<string, string>;
  body: string | undefined;
  now: number;
  scenario: MockScenario;
  session: StoredSession;
  user: StoredUser;
}

export interface MockStore {
  readonly adminPath: string;
  readonly autoLoginDefault: boolean;
  readonly getNow: () => number;
  activeScenario: MockScenario;
  users: StoredUser[];
  sessions: Map<string, StoredSession>;
  inviteCodes: InviteCodeDto[];
  redemptionCodes: RedemptionCodeDto[];
  ledger: Array<LedgerEntryDto & { userId: string }>;
  virtualKeys: StoredVirtualKey[];
  channels: ChannelDto[];
  pricings: ModelPricingDto[];
  usageLogs: UsageLogDto[];
  loginFailuresByIp: Map<string, number>;
  nextId: (prefix: string) => string;
  seedInitialState: () => void;
  errorResponse: (
    status: number,
    code: ApiErrorCode,
    message: string,
    optionsErr?: { fields?: Record<string, string>; headers?: Record<string, string> },
  ) => MockHttpResponse;
  buildSessionCookie: (token: string, maxAgeSec?: number) => string;
  clearSessionCookie: () => string;
}

export const DEFAULT_SESSION_TOKEN = "sess_dev_default_admin";
const DEFAULT_CSRF_TOKEN = "csrf_pilot_dev_token_01";

const VALID_SCENARIOS = new Set<MockScenario>([
  "default",
  "empty",
  "filtered-empty",
  "dense",
  "degraded",
  "offline",
  "session-expired",
]);

export function isMockScenario(val: string | null | undefined): val is MockScenario {
  return Boolean(val && VALID_SCENARIOS.has(val as MockScenario));
}

export function parseSseStream(raw: string): SseParsedFrame[] {
  const blocks = raw.split("\n\n");
  const frames: SseParsedFrame[] = [];
  for (const block of blocks) {
    const lines = block.split("\n").filter((l) => l.length > 0 && !l.startsWith(":"));
    if (lines.length === 0) continue;
    let event = "message";
    const dataParts: string[] = [];
    for (const line of lines) {
      if (line.startsWith("event:")) {
        event = line.slice(6).trim();
      } else if (line.startsWith("data:")) {
        dataParts.push(line.slice(5).trim());
      }
    }
    if (dataParts.length > 0) {
      frames.push({ event, data: dataParts.join("\n") });
    }
  }
  return frames;
}

export function maskSecret(raw: string, prefix = "sk-"): string {
  const trimmed = raw.trim();
  if (trimmed.length <= 10) return `${prefix}••••${trimmed.slice(-4) || "0000"}`;
  return `${trimmed.slice(0, Math.min(11, trimmed.length - 4))}...${trimmed.slice(-4)}`;
}

export function safeDecodeSegment(raw: string): string | null {
  try {
    return decodeURIComponent(raw);
  } catch {
    return null;
  }
}

export function parseCookies(cookieHeader: string | undefined): Record<string, string> {
  const result: Record<string, string> = {};
  if (!cookieHeader) return result;
  for (const part of cookieHeader.split(";")) {
    const idx = part.indexOf("=");
    if (idx <= 0) continue;
    const k = part.slice(0, idx).trim();
    const v = part.slice(idx + 1).trim();
    // RFC 6265 §5.4 浏览器将更长 Path 的同名 Cookie 排在前面，保留首个值防根路径同名 Cookie 覆盖
    if (k && !(k in result)) {
      const decoded = safeDecodeSegment(v);
      if (decoded !== null) result[k] = decoded;
    }
  }
  return result;
}

export function normalizeHeaders(headers?: Record<string, string | undefined>): Record<string, string> {
  const out: Record<string, string> = {};
  if (!headers) return out;
  for (const [k, v] of Object.entries(headers)) {
    if (typeof v === "string") out[k.toLowerCase()] = v;
  }
  return out;
}

export function parseJsonBody<T>(raw: string | undefined): T | null {
  if (!raw) return null;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return null;
  }
}

export function jsonResponse(
  status: number,
  payload: unknown,
  extraHeaders?: Record<string, string>,
): MockHttpResponse {
  return {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
      "x-content-type-options": "nosniff",
      ...extraHeaders,
    },
    body: JSON.stringify(payload),
  };
}

export function empty204(extraHeaders?: Record<string, string>): MockHttpResponse {
  return {
    status: 204,
    headers: {
      "cache-control": "no-store",
      "x-content-type-options": "nosniff",
      ...extraHeaders,
    },
    body: "",
  };
}

export function stripStoredKey(k: StoredVirtualKey): VirtualKeyDto {
  return {
    id: k.id,
    name: k.name,
    keyMask: k.keyMask,
    enabled: k.enabled,
    rpmLimit: k.rpmLimit,
    quotaLimitNanoUsd: k.quotaLimitNanoUsd,
    quotaUsedNanoUsd: k.quotaUsedNanoUsd,
    allowedModels: [...k.allowedModels],
    expiresAtMs: k.expiresAtMs,
    version: k.version,
    lastUsedAtMs: k.lastUsedAtMs,
    createdAtMs: k.createdAtMs,
    updatedAtMs: k.updatedAtMs,
  };
}

export function resolveEffectiveScenario(
  store: MockStore,
  urlObj: URL,
  headers: Record<string, string>,
  cookies: Record<string, string>,
): MockScenario {
  const fromQuery = urlObj.searchParams.get("__scenario");
  if (isMockScenario(fromQuery)) return fromQuery;

  const fromHeader = headers["x-mock-scenario"];
  if (isMockScenario(fromHeader)) return fromHeader;

  const referer = headers["referer"];
  if (referer) {
    try {
      const refUrl = new URL(referer);
      const refScenario = refUrl.searchParams.get("__scenario");
      if (isMockScenario(refScenario)) return refScenario;
    } catch {
      /* ignore malformed referer */
    }
  }

  const fromCookie = cookies["pilot_mock_scenario"];
  if (isMockScenario(fromCookie)) return fromCookie;

  return store.activeScenario;
}

export function applyDegradedMutationsIfNeeded(store: MockStore, now: number): void {
  const primary = store.channels[0];
  const secondKey = primary?.keys[1];
  if (secondKey && secondKey.cooldownUntilMs === null) {
    secondKey.cooldownUntilMs = now + 45_000;
    secondKey.consecutiveFailures = 4;
    secondKey.lastError = "Upstream 429 rate_limit_exceeded";
  }
}

export function resolveSession(
  store: MockStore,
  headers: Record<string, string>,
  cookies: Record<string, string>,
  now: number,
): { session: StoredSession; user: StoredUser } | null {
  const cookieToken = cookies["pilot_session"];
  const effectiveToken = cookieToken ?? (store.autoLoginDefault ? DEFAULT_SESSION_TOKEN : undefined);
  if (!effectiveToken) return null;

  const sess = store.sessions.get(effectiveToken);
  if (!sess || sess.expiresAtMs <= now) {
    if (sess) store.sessions.delete(effectiveToken);
    return null;
  }

  const user = store.users.find((u) => u.id === sess.userId);
  if (!user || user.status !== "active") {
    store.sessions.delete(effectiveToken);
    return null;
  }

  if (headers["x-mock-unauthenticated"] === "1") return null;

  return { session: sess, user };
}

export function buildBootstrapPayload(
  store: MockStore,
  user: StoredUser,
  sess: StoredSession,
  scenario: MockScenario,
  now: number,
): BootstrapResponse {
  const userKeys =
    scenario === "empty" ? [] : store.virtualKeys.filter((k) => k.userId === user.id && k.enabled);
  const healthyChannels =
    scenario === "empty"
      ? 0
      : store.channels.filter(
          (ch) =>
            ch.enabled &&
            ch.keys.some((k) => k.enabled && (k.cooldownUntilMs === null || k.cooldownUntilMs <= now)),
        ).length;
  const availableModels: AvailableModelDto[] = store.pricings
    .filter((p) => p.enabled)
    .map((p) => ({
      modelId: p.modelId,
      displayName: p.displayName,
      inputNanoPer1m: p.inputNanoPer1m,
      cachedInputNanoPer1m: p.cachedInputNanoPer1m,
      outputNanoPer1m: p.outputNanoPer1m,
    }));

  const userLogs = scenario === "empty" ? [] : store.usageLogs.filter((l) => l.userId === user.id);
  const todaySpend = userLogs.reduce((acc, l) => acc + l.costNanoUsd, 0);

  return {
    serverNowMs: now,
    session: {
      userId: user.id,
      email: user.email,
      displayName: user.displayName,
      role: user.role,
      csrfToken: sess.csrfToken,
    },
    summary: {
      balanceNanoUsd:
        scenario === "empty" ? 0 : scenario === "degraded" ? 850_000_000 : user.balanceNanoUsd,
      todaySpendNanoUsd: scenario === "empty" ? 0 : todaySpend,
      todayRequests: scenario === "empty" ? 0 : userLogs.length,
      activeKeysCount: scenario === "dense" ? Math.max(24, userKeys.length) : userKeys.length,
      healthyChannelsCount: healthyChannels,
    },
    availableModels,
  };
}

export function buildDenseVirtualKeys(
  store: MockStore,
  userId: string,
  now: number,
): VirtualKeyDto[] {
  const owned = store.virtualKeys.filter((k) => k.userId === userId).map(stripStoredKey);
  const extras: VirtualKeyDto[] = Array.from({ length: 22 }, (_, i) => ({
    id: `vk_dense_${String(i + 1).padStart(2, "0")}`,
    name: `高并发微服务工作负载网关凭证组 #${i + 1} (Region-AP-Northeast)`,
    keyMask: `sk-pilot-d${String(i + 1).padStart(2, "0")}...9f${String(i + 10).slice(-2)}`,
    enabled: i % 6 !== 0,
    rpmLimit: 120 + (i % 5) * 180,
    quotaLimitNanoUsd: i % 4 === 0 ? null : 25_000_000_000,
    quotaUsedNanoUsd: (i * 1_350_000_000) % 24_000_000_000,
    allowedModels: i % 3 === 0 ? [] : ["gpt-6.2-astra", "gpt-6.2-sol", "claude-opus-5-5"],
    expiresAtMs: i % 5 === 0 ? now + 3 * 86_400_000 : null,
    version: 1,
    lastUsedAtMs: now - i * 35_000,
    createdAtMs: now - (i + 2) * 86_400_000,
    updatedAtMs: now - i * 18_000,
  }));
  return [...owned, ...extras];
}

export function createMockStore(options?: MockEngineOptions): MockStore {
  const adminPath = (options?.adminPath ?? "/console").replace(/\/+$/, "") || "/console";
  const autoLoginDefault = options?.autoLoginDefault ?? true;
  const getNow = options?.now ?? (() => Date.now());

  let seq = 100;
  const nextId = (prefix: string): string => {
    seq += 1;
    return `${prefix}_${seq.toString(36)}`;
  };

  const store: MockStore = {
    adminPath,
    autoLoginDefault,
    getNow,
    activeScenario: "default",
    users: [],
    sessions: new Map(),
    inviteCodes: [],
    redemptionCodes: [],
    ledger: [],
    virtualKeys: [],
    channels: [],
    pricings: [],
    usageLogs: [],
    loginFailuresByIp: new Map(),
    nextId,
    seedInitialState: () => {
      const baseNow = getNow();
      seq = 100;
      store.loginFailuresByIp = new Map();

      store.users = [
        {
          id: "usr_admin",
          email: "admin@pilot.local",
          displayName: "Pilot Admin",
          password: "pilot-admin-123",
          role: "admin",
          status: "active",
          balanceNanoUsd: 42_800_000_000,
          createdAtMs: baseNow - 14 * 86_400_000,
          updatedAtMs: baseNow - 3_600_000,
        },
        {
          id: "usr_alice",
          email: "alice@pilot.local",
          displayName: "Alice Chen",
          password: "pilot-user-123",
          role: "user",
          status: "active",
          balanceNanoUsd: 15_250_000_000,
          createdAtMs: baseNow - 7 * 86_400_000,
          updatedAtMs: baseNow - 1_800_000,
        },
      ];

      store.sessions = new Map();
      if (autoLoginDefault) {
        store.sessions.set(DEFAULT_SESSION_TOKEN, {
          token: DEFAULT_SESSION_TOKEN,
          userId: "usr_admin",
          csrfToken: DEFAULT_CSRF_TOKEN,
          expiresAtMs: baseNow + 7 * 86_400_000,
        });
      }

      store.inviteCodes = [
        {
          code: "PILOT-INV-2026A",
          note: "内测研发组首批邀请码",
          createdBy: "usr_admin",
          usedBy: null,
          usedAtMs: null,
          revokedAtMs: null,
          expiresAtMs: baseNow + 30 * 86_400_000,
          createdAtMs: baseNow - 5 * 86_400_000,
        },
        {
          code: "PILOT-INV-USED",
          note: "已核销样本",
          createdBy: "usr_admin",
          usedBy: "usr_alice",
          usedAtMs: baseNow - 7 * 86_400_000,
          revokedAtMs: null,
          expiresAtMs: null,
          createdAtMs: baseNow - 8 * 86_400_000,
        },
      ];

      store.redemptionCodes = [
        {
          code: "PILOT-GIFT-10USD",
          amountNanoUsd: 10_000_000_000,
          batchTag: "2026-Q4-LAUNCH",
          createdBy: "usr_admin",
          redeemedBy: null,
          redeemedAtMs: null,
          revokedAtMs: null,
          expiresAtMs: baseNow + 30 * 86_400_000,
          createdAtMs: baseNow - 2 * 86_400_000,
        },
        {
          code: "PILOT-GIFT-USED",
          amountNanoUsd: 5_000_000_000,
          batchTag: "2026-Q4-LAUNCH",
          createdBy: "usr_admin",
          redeemedBy: "usr_alice",
          redeemedAtMs: baseNow - 86_400_000,
          revokedAtMs: null,
          expiresAtMs: null,
          createdAtMs: baseNow - 3 * 86_400_000,
        },
      ];

      store.ledger = [
        {
          id: "led_01",
          userId: "usr_admin",
          kind: "redeem",
          deltaNanoUsd: 50_000_000_000,
          balanceAfterNanoUsd: 50_000_000_000,
          refId: "PILOT-INIT-50USD",
          note: "初始充值码核销",
          createdAtMs: baseNow - 5 * 86_400_000,
        },
        {
          id: "led_02",
          userId: "usr_admin",
          kind: "usage_charge",
          deltaNanoUsd: -7_200_000_000,
          balanceAfterNanoUsd: 42_800_000_000,
          refId: "req_batch_summary",
          note: "API 调用累计结算",
          createdAtMs: baseNow - 1_200_000,
        },
      ];

      store.virtualKeys = [
        {
          id: "vk_prod_main",
          userId: "usr_admin",
          name: "主力研发网关 Key",
          rawKey: "sk-pilot-7f3a8b9c0d1e2f3a9c1d",
          keyMask: "sk-pilot-7f...9c1d",
          enabled: true,
          rpmLimit: 240,
          quotaLimitNanoUsd: 50_000_000_000,
          quotaUsedNanoUsd: 7_200_000_000,
          allowedModels: ["gpt-6.2-astra", "gpt-6.2-sol", "claude-opus-5-5"],
          expiresAtMs: null,
          version: 1,
          lastUsedAtMs: baseNow - 42_000,
          createdAtMs: baseNow - 10 * 86_400_000,
          updatedAtMs: baseNow - 3_600_000,
        },
        {
          id: "vk_eval_ci",
          userId: "usr_admin",
          name: "CI 回归评测只读低配额",
          rawKey: "sk-pilot-22b44c66d88e00f14a2e",
          keyMask: "sk-pilot-22...4a2e",
          enabled: true,
          rpmLimit: 60,
          quotaLimitNanoUsd: 5_000_000_000,
          quotaUsedNanoUsd: 1_850_000_000,
          allowedModels: ["gpt-6.2-sol"],
          expiresAtMs: baseNow + 14 * 86_400_000,
          version: 1,
          lastUsedAtMs: baseNow - 320_000,
          createdAtMs: baseNow - 4 * 86_400_000,
          updatedAtMs: baseNow - 320_000,
        },
        {
          id: "vk_alice_app",
          userId: "usr_alice",
          name: "Alice 个人助手",
          rawKey: "sk-pilot-99a88b77c66d55e4110f",
          keyMask: "sk-pilot-99...110f",
          enabled: true,
          rpmLimit: 60,
          quotaLimitNanoUsd: 20_000_000_000,
          quotaUsedNanoUsd: 4_750_000_000,
          allowedModels: [],
          expiresAtMs: null,
          version: 1,
          lastUsedAtMs: baseNow - 600_000,
          createdAtMs: baseNow - 6 * 86_400_000,
          updatedAtMs: baseNow - 600_000,
        },
      ];

      store.channels = [
        {
          id: "ch_openai_primary",
          name: "OpenAI US-East 主力池",
          baseUrl: "https://api.openai.com/v1",
          upstreamProtocol: "openai",
          useOutboundProxy: true,
          priority: 1,
          weight: 100,
          enabled: true,
          injectIncludeUsage: true,
          modelMap: {
            "gpt-6.2-astra": "gpt-6.2-astra",
            "gpt-6.2-sol": "gpt-6.2-sol",
          },
          timeoutMs: 30_000,
          version: 1,
          keys: [
            {
              id: "chk_oa_1",
              label: "Tier-5 主号 #1",
              keyMask: "sk-proj-88a...3f91",
              hasSecret: true,
              enabled: true,
              cooldownUntilMs: null,
              consecutiveFailures: 0,
              lastError: null,
              lastUsedAtMs: baseNow - 18_000,
              createdAtMs: baseNow - 12 * 86_400_000,
            },
            {
              id: "chk_oa_2",
              label: "Tier-5 备号 #2",
              keyMask: "sk-proj-19c...7b20",
              hasSecret: true,
              enabled: true,
              cooldownUntilMs: null,
              consecutiveFailures: 0,
              lastError: null,
              lastUsedAtMs: baseNow - 95_000,
              createdAtMs: baseNow - 12 * 86_400_000,
            },
          ],
          createdAtMs: baseNow - 12 * 86_400_000,
          updatedAtMs: baseNow - 3_600_000,
        },
        {
          id: "ch_mock_local",
          name: "Mock 确定性流仿真器",
          baseUrl: "mock://deterministic",
          upstreamProtocol: "openai",
          useOutboundProxy: true,
          priority: 2,
          weight: 50,
          enabled: true,
          injectIncludeUsage: true,
          modelMap: {},
          timeoutMs: 15_000,
          version: 1,
          keys: [
            {
              id: "chk_mock_1",
              label: "内置仿真凭证",
              keyMask: "sk-mock-...0001",
              hasSecret: true,
              enabled: true,
              cooldownUntilMs: null,
              consecutiveFailures: 0,
              lastError: null,
              lastUsedAtMs: baseNow - 300_000,
              createdAtMs: baseNow - 10 * 86_400_000,
            },
          ],
          createdAtMs: baseNow - 10 * 86_400_000,
          updatedAtMs: baseNow - 3_600_000,
        },
      ];

      store.pricings = [
        {
          modelId: "gpt-6.2-sol",
          displayName: "GPT-6.2 Sol",
          inputNanoPer1m: 2_000_000_000,
          cachedInputNanoPer1m: 100_000_000,
          outputNanoPer1m: 10_000_000_000,
          enabled: true,
          updatedAtMs: baseNow - 7 * 86_400_000,
        },
        {
          modelId: "gpt-6.2-astra",
          displayName: "GPT-6.2 Astra",
          inputNanoPer1m: 8_000_000_000,
          cachedInputNanoPer1m: 400_000_000,
          outputNanoPer1m: 40_000_000_000,
          enabled: true,
          updatedAtMs: baseNow - 7 * 86_400_000,
        },
        {
          modelId: "claude-opus-5-5",
          displayName: "Claude Opus 5.5",
          inputNanoPer1m: 4_000_000_000,
          cachedInputNanoPer1m: 200_000_000,
          outputNanoPer1m: 20_000_000_000,
          enabled: true,
          updatedAtMs: baseNow - 5 * 86_400_000,
        },
        {
          modelId: "claude-sonnet-5-5",
          displayName: "Claude Sonnet 5.5",
          inputNanoPer1m: 2_000_000_000,
          cachedInputNanoPer1m: 100_000_000,
          outputNanoPer1m: 10_000_000_000,
          enabled: true,
          updatedAtMs: baseNow - 5 * 86_400_000,
        },
        {
          modelId: "claude-haiku-5-5",
          displayName: "Claude Haiku 5.5",
          inputNanoPer1m: 100_000_000,
          cachedInputNanoPer1m: 10_000_000,
          outputNanoPer1m: 500_000_000,
          enabled: true,
          updatedAtMs: baseNow - 4 * 86_400_000,
        },
        {
          modelId: "deepseek-v4-pro",
          displayName: "DeepSeek V4 Pro",
          inputNanoPer1m: 1_320_000_000,
          cachedInputNanoPer1m: 44_000_000,
          outputNanoPer1m: 3_960_000_000,
          enabled: true,
          updatedAtMs: baseNow - 3 * 86_400_000,
        },
        {
          modelId: "deepseek-v4-flash",
          displayName: "DeepSeek V4 Flash",
          inputNanoPer1m: 300_000_000,
          cachedInputNanoPer1m: 6_000_000,
          outputNanoPer1m: 1_200_000_000,
          enabled: true,
          updatedAtMs: baseNow - 2 * 86_400_000,
        },
        {
          modelId: "text-embedding-3-small",
          displayName: "Text Embedding 3 Small",
          inputNanoPer1m: 20_000_000,
          cachedInputNanoPer1m: null,
          outputNanoPer1m: 0,
          enabled: true,
          updatedAtMs: baseNow - 2 * 86_400_000,
        },
      ];

      const modelsCycle = [
        "gpt-6.2-sol",
        "gpt-6.2-astra",
        "claude-opus-5-5",
        "claude-sonnet-5-5",
        "deepseek-v4-pro",
      ] as const;
      store.usageLogs = Array.from({ length: 18 }, (_, i) => {
        const model = modelsCycle[i % modelsCycle.length] ?? "gpt-6.2-sol";
        const isErr = i === 4 || i === 13;
        const createdAtMs = baseNow - (i + 1) * 48_000;
        return {
          id: `ulg_${String(18 - i).padStart(4, "0")}`,
          requestId: `req_01j9x8k${String(18 - i).padStart(3, "0")}`,
          userId: i % 5 === 0 ? "usr_alice" : "usr_admin",
          virtualKeyId: i % 5 === 0 ? "vk_alice_app" : "vk_prod_main",
          virtualKeyMask: i % 5 === 0 ? "sk-pilot-99...110f" : "sk-pilot-7f...9c1d",
          channelId: "ch_openai_primary",
          channelName: "OpenAI US-East 主力池",
          model,
          isStream: i % 3 !== 0,
          statusCode: isErr ? 429 : 200,
          errorCode: isErr ? "RATE_LIMITED" : null,
          promptTokens: isErr ? 0 : 120 + i * 18,
          cachedTokens: isErr || i % 3 === 1 ? 0 : Math.min(64 + i * 8, 120 + i * 18),
          completionTokens: isErr ? 0 : 240 + i * 26,
          isEstimatedUsage: i === 7,
          costNanoUsd: isErr ? 0 : 185_000 + i * 42_000,
          ttftMs: isErr ? null : 115 + (i % 6) * 28,
          durationMs: isErr ? 92 : 680 + (i % 7) * 190,
          failoverAttempts: i === 2 ? 1 : 0,
          createdAtMs,
        };
      });
    },
    errorResponse: (status, code, message, optionsErr) => {
      const now = getNow();
      const envelope: ApiErrorEnvelope = {
        error: {
          code,
          message,
          requestId: nextId("req"),
          ...(optionsErr?.fields ? { fields: optionsErr.fields } : {}),
        },
        serverNowMs: now,
      };
      return jsonResponse(status, envelope, optionsErr?.headers);
    },
    buildSessionCookie: (token, maxAgeSec = 604_800) =>
      `pilot_session=${encodeURIComponent(token)}; HttpOnly; SameSite=Lax; Path=${adminPath}; Max-Age=${maxAgeSec}`,
    clearSessionCookie: () =>
      autoLoginDefault
        ? `pilot_session=__logged_out__; HttpOnly; SameSite=Lax; Path=${adminPath}; Max-Age=604800`
        : `pilot_session=; HttpOnly; SameSite=Lax; Path=${adminPath}; Max-Age=0`,
  };

  store.seedInitialState();
  return store;
}
