/**
 * Pilot Gate 全栈契约类型定义（严格对齐后端 HTTP/SSE DTO 与 ARCHITECTURE.md，JSON 统一 camelCase）。
 * shared 层严禁反向引用 features/*。
 */

export type ApiErrorCode =
  | "INVALID_CREDENTIALS"
  | "SESSION_EXPIRED"
  | "FORBIDDEN"
  | "CSRF_ORIGIN_MISMATCH"
  | "CSRF_TOKEN_INVALID"
  | "CSRF_VALIDATION_FAILED"
  | "VALIDATION_FAILED"
  | "SSRF_BLOCKED"
  | "CODE_INVALID"
  | "NOT_FOUND"
  | "CONFLICT_ALREADY_USED"
  | "CONFLICT_STALE_VERSION"
  | "CHANNEL_CONFLICT"
  | "INSUFFICIENT_QUOTA"
  | "MODEL_NOT_ALLOWED"
  | "RATE_LIMITED"
  | "INTERNAL_ERROR"
  | "UPSTREAM_ERROR"
  | "UPSTREAM_STREAM_TIMEOUT"
  | "UPSTREAM_STREAM_INTERRUPTED";

export interface ApiErrorBody {
  code: ApiErrorCode;
  message: string;
  requestId: string;
  fields?: Record<string, string>;
}

export interface ApiErrorEnvelope {
  error: ApiErrorBody;
  serverNowMs: number;
}

export type UserRole = "admin" | "user";
export type UserStatus = "active" | "disabled";

export interface SessionDto {
  userId: string;
  email: string;
  displayName: string;
  role: UserRole;
  csrfToken: string;
}

export interface BootstrapSummaryDto {
  balanceNanoUsd: number;
  todaySpendNanoUsd: number;
  todayRequests: number;
  activeKeysCount: number;
  healthyChannelsCount: number;
}

export interface AvailableModelDto {
  modelId: string;
  displayName: string;
  inputNanoPer1m: number;
  cachedInputNanoPer1m: number | null;
  outputNanoPer1m: number;
}

export interface BootstrapResponse {
  serverNowMs: number;
  session: SessionDto;
  summary: BootstrapSummaryDto;
  availableModels: AvailableModelDto[];
}

export interface LoginRequest {
  email: string;
  password: string;
}

export interface RegisterRequest {
  email: string;
  displayName: string;
  password: string;
  inviteCode: string;
}

export type LedgerKind = "redeem" | "admin_adjust" | "usage_charge";

export interface WalletBucketDto {
  bucketStartMs: number;
  label: string;
  spendNanoUsd: number;
  requests: number;
  failedRequests: number;
}

export interface LedgerEntryDto {
  id: string;
  kind: LedgerKind;
  deltaNanoUsd: number;
  balanceAfterNanoUsd: number;
  refId: string | null;
  note: string;
  createdAtMs: number;
}

export interface WalletOverviewResponse {
  serverNowMs: number;
  balanceNanoUsd: number;
  totalRedeemedNanoUsd: number;
  spend24hNanoUsd: number;
  buckets: WalletBucketDto[];
  ledger: LedgerEntryDto[];
}

export interface RedeemRequest {
  code: string;
}

export interface RedeemResponse {
  serverNowMs: number;
  redeemedNanoUsd: number;
  balanceNanoUsd: number;
  ledgerItem: LedgerEntryDto;
}

export interface AdminUserDto {
  id: string;
  email: string;
  displayName: string;
  role: UserRole;
  status: UserStatus;
  balanceNanoUsd: number;
  activeKeysCount: number;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface InviteCodeDto {
  code: string;
  note: string;
  createdBy: string;
  usedBy: string | null;
  usedAtMs: number | null;
  expiresAtMs: number | null;
  createdAtMs: number;
}

export interface RedemptionCodeDto {
  code: string;
  amountNanoUsd: number;
  batchTag: string;
  createdBy: string;
  redeemedBy: string | null;
  redeemedAtMs: number | null;
  expiresAtMs: number | null;
  createdAtMs: number;
}

export interface AdminTenantsResponse {
  serverNowMs: number;
  users: AdminUserDto[];
  inviteCodes: InviteCodeDto[];
  redemptionCodes: RedemptionCodeDto[];
}

export interface AdjustBalanceRequest {
  deltaNanoUsd: number;
  note: string;
}

export interface UpdateUserStatusRequest {
  status: UserStatus;
}

export interface CreateInvitesRequest {
  count: number;
  note?: string;
  expiresInDays?: number;
}

export interface CreateRedemptionsRequest {
  count: number;
  amountNanoUsd: number;
  batchTag?: string;
  expiresInDays?: number;
}

export interface VirtualKeyDto {
  id: string;
  name: string;
  keyMask: string;
  enabled: boolean;
  rpmLimit: number;
  quotaLimitNanoUsd: number | null;
  quotaUsedNanoUsd: number;
  allowedModels: string[];
  expiresAtMs: number | null;
  version: number;
  lastUsedAtMs: number | null;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface ListKeysResponse {
  serverNowMs: number;
  keys: VirtualKeyDto[];
}

export interface CreateKeyRequest {
  name: string;
  rpmLimit: number;
  quotaLimitNanoUsd: number | null;
  allowedModels: string[];
  expiresAtMs: number | null;
}

export interface CreateKeyResponse {
  serverNowMs: number;
  key: VirtualKeyDto;
  plaintextKey: string;
}

export interface UpdateKeyRequest {
  expectedVersion: number;
  name?: string;
  enabled?: boolean;
  rpmLimit?: number;
  quotaLimitNanoUsd?: number | null;
  allowedModels?: string[];
  expiresAtMs?: number | null;
}

export interface UpdateKeyResponse {
  serverNowMs: number;
  key: VirtualKeyDto;
}

export interface ChannelKeyDto {
  id: string;
  label: string;
  keyMask: string;
  hasSecret: true;
  enabled: boolean;
  cooldownUntilMs: number | null;
  consecutiveFailures: number;
  lastError: string | null;
  lastUsedAtMs: number | null;
  createdAtMs: number;
}

export interface ChannelDto {
  id: string;
  name: string;
  baseUrl: string;
  priority: number;
  weight: number;
  enabled: boolean;
  injectIncludeUsage: boolean;
  modelMap: Record<string, string>;
  timeoutMs: number;
  version: number;
  keys: ChannelKeyDto[];
  createdAtMs: number;
  updatedAtMs: number;
}

export interface ListChannelsResponse {
  serverNowMs: number;
  channels: ChannelDto[];
}

export interface CreateChannelRequest {
  name: string;
  baseUrl: string;
  priority: number;
  weight: number;
  enabled?: boolean;
  injectIncludeUsage?: boolean;
  modelMap: Record<string, string>;
  timeoutMs?: number;
  initialKeys?: Array<{ label: string; secret: string }>;
}

export interface UpdateChannelRequest {
  expectedVersion: number;
  name?: string;
  baseUrl?: string;
  priority?: number;
  weight?: number;
  enabled?: boolean;
  injectIncludeUsage?: boolean;
  modelMap?: Record<string, string>;
  timeoutMs?: number;
}

export interface AddChannelKeyRequest {
  label: string;
  secret: string;
}

export interface UpdateChannelKeyRequest {
  enabled?: boolean;
  label?: string;
  secret?: string;
}

export interface ModelPricingDto {
  modelId: string;
  displayName: string;
  inputNanoPer1m: number;
  cachedInputNanoPer1m: number | null;
  outputNanoPer1m: number;
  enabled: boolean;
  updatedAtMs: number;
}

export interface ListPricingsResponse {
  serverNowMs: number;
  pricings: ModelPricingDto[];
}

export interface UpsertPricingRequest {
  displayName: string;
  inputNanoPer1m: number;
  cachedInputNanoPer1m?: number | null;
  outputNanoPer1m: number;
  enabled: boolean;
}

export interface PlaygroundMessageDto {
  role: "system" | "user" | "assistant";
  content: string;
}

export interface PlaygroundRequest {
  virtualKeyId?: string;
  rawApiKey?: string;
  model: string;
  messages: PlaygroundMessageDto[];
  maxTokens?: number;
  temperature?: number;
  stream?: boolean;
}

export interface PlaygroundMetaEvent {
  requestId: string;
  serverNowMs: number;
  model: string;
  keyMask: string;
}

export interface PlaygroundDeltaEvent {
  content?: string;
  reasoning?: string;
}

export interface PlaygroundDoneEvent {
  ttftMs: number;
  durationMs: number;
  promptTokens: number;
  cachedTokens: number;
  completionTokens: number;
  isEstimatedUsage: boolean;
  costNanoUsd: number;
  tps: number;
  balanceAfterNanoUsd: number;
}

export interface PlaygroundErrorEvent {
  code: ApiErrorCode;
  message: string;
  status: number;
  retryAfterSec?: number;
}

export interface UsageLogDto {
  id: string;
  requestId: string;
  userId: string;
  virtualKeyId: string | null;
  virtualKeyMask: string;
  channelId: string | null;
  channelName: string | null;
  model: string;
  isStream: boolean;
  statusCode: number;
  errorCode: string | null;
  promptTokens: number;
  cachedTokens: number;
  completionTokens: number;
  isEstimatedUsage: boolean;
  costNanoUsd: number;
  ttftMs: number | null;
  durationMs: number;
  failoverAttempts: number;
  createdAtMs: number;
}

export interface ListLogsResponse {
  serverNowMs: number;
  items: UsageLogDto[];
  nextCursor: string | null;
}

export interface LiveTrafficBucketDto {
  secondEpoch: number;
  label: string;
  requests: number;
  errors: number;
  tokens: number;
}

export interface LiveEventDto {
  id: string;
  requestId: string;
  model: string;
  virtualKeyMask: string;
  channelName: string | null;
  statusCode: number;
  durationMs: number;
  costNanoUsd: number;
  createdAtMs: number;
}

export interface LiveMetaEvent {
  serverNowMs: number;
  buckets: LiveTrafficBucketDto[];
  recentEvents: LiveEventDto[];
}

export interface LiveTickEvent {
  serverNowMs: number;
  bucket: LiveTrafficBucketDto;
  latestEvent?: LiveEventDto;
}

export type MockScenario =
  | "default"
  | "empty"
  | "filtered-empty"
  | "dense"
  | "degraded"
  | "offline"
  | "session-expired";
