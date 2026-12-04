# Pilot Gate 全栈契约与架构规划表 (`docs/contracts.md`)

> 本文档为阶段 3（Slice 0 – Slice 6）前后端与有状态 Mock 并行开发的**唯一协议真相源**。所有 Rust Handler、SQL 迁移、Vite `configureServer` 有状态 Mock 与 React/TypeScript 客户端必须严格对齐本文档的字段名（JSON 统一 `camelCase`）、状态码、错误码与 SSE 帧格式。

---

## 1. 平面路由与安全头契约

### 1.1 路由前缀
- **根路径引导**：`GET /` 返回 `307 Temporary Redirect`（`Location: {ADMIN_PATH}/`，`Cache-Control: no-store`、`X-Content-Type-Options: nosniff`）；其余未匹配顶层路径返回 `404`。
- **健康探针**：`GET /healthz`
  - 正常：`200 OK` `{ "status": "ok", "serverNowMs": 1764842400000 }`
  - 停机排空中：`503 Service Unavailable`
- **数据面（OpenAI 兼容，仅认 `Authorization: Bearer sk-pilot-...`，忽略 Cookie；子树内局部挂载无凭据 `CorsLayer` 放行 `GET/POST/OPTIONS` 与 `Authorization/Content-Type/X-Request-Id`）**：
  - `GET /v1/models`
  - `POST /v1/chat/completions`
  - `POST /v1/embeddings`
- **管控面（默认 `ADMIN_PATH = "/console"`，可由 `--admin-path` / `PILOT_ADMIN_PATH` 配置，去除尾随 `/`）**：
  - 静态资源：`GET {ADMIN_PATH}/assets/{*path}`（免登录，`..` 或 `\` 返回 `404`，响应头含 `Cache-Control: public, max-age=31536000, immutable`、`X-Content-Type-Options: nosniff`）
  - 管控 API：`{ADMIN_PATH}/api/*`（响应头含 `Cache-Control: no-store`、`X-Content-Type-Options: nosniff`；未知 API 子路径返回结构化 `404 NOT_FOUND` JSON，绝不回退为 SPA HTML）
  - 控制台 HTML 入口：`GET {ADMIN_PATH}`、`GET {ADMIN_PATH}/` 及非 `/api`、非 `/assets` 的前端子路由（如 `{ADMIN_PATH}/keys`、开发态 `{ADMIN_PATH}/__showcase`）统一返回注入了本次请求随机 Nonce 的 `index.html`。

### 1.2 严格 CSP 与 HTML 注入契约
每次返回管控面 HTML 时生成 16 字节随机高熵 Base64 Nonce，设置响应头：
```http
Content-Security-Policy: default-src 'self'; script-src 'nonce-{NONCE}'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'
Cache-Control: no-store
X-Frame-Options: DENY
X-Content-Type-Options: nosniff
Referrer-Policy: no-referrer
X-Robots-Tag: noindex, nofollow
```
并对模板执行全局替换：
1. `"./assets/` → `"{ADMIN_PATH}/assets/`（同时兼容 `href="./favicon.svg"` 等相对静态引用）
2. `__ADMIN_PATH__` → `{ADMIN_PATH}`
3. `__CSP_NONCE__` → `{NONCE}`（**全局替换每一处**，严禁只替第一处）

### 1.3 会话 Cookie 与双重 CSRF 防护
- Cookie 名：`pilot_session`
- 属性：`HttpOnly; SameSite=Lax; Path={ADMIN_PATH}`（生产态或 `--cookie-secure=true` 时附带 `Secure`；`Max-Age=604800` 即 7 天；登出或 `SESSION_EXPIRED` 时回写 `Max-Age=0` 同 `Path` 清除）。
- 写操作（`POST` / `PUT` / `PATCH` / `DELETE`）防护：
  1. 若请求头含 `Origin`，校验其 `host` 与当前请求 `Host` 完全一致，否则拒绝 `403 CSRF_ORIGIN_MISMATCH`。
  2. 除 `POST {ADMIN_PATH}/api/auth/login` 与 `POST {ADMIN_PATH}/api/auth/register` 外，所有管控面写接口强制要求请求头 `X-CSRF-Token` 与当前会话的 `csrfToken` 恒定时间比对一致，否则拒绝 `403 CSRF_TOKEN_INVALID`。

---

## 2. 对偶错误信封与状态码矩阵

### 2.1 管控面错误响应（`{ADMIN_PATH}/api/*`）
```json
{
  "error": {
    "code": "CONFLICT_STALE_VERSION",
    "message": "配置已被其他会话更新，请刷新后比对修改",
    "requestId": "req_01j9x8k2m4",
    "fields": { "rpmLimit": "必须在 1 到 10000 之间" }
  },
  "serverNowMs": 1764842400000
}
```
（`fields` 无字段级错误时省略）

| 场景 | 状态码 | `error.code` |
|---|---|---|
| 邮箱或密码错误 | `401` | `INVALID_CREDENTIALS` |
| 未登录 / Cookie 失效 / 账号被禁用 | `401` | `SESSION_EXPIRED` |
| 普通租户访问 `/api/admin/*` 或越权访问他人资源 | `403` | `FORBIDDEN` |
| CSRF Origin 或 Token 校验失败 | `403` | `CSRF_VALIDATION_FAILED` |
| 入参校验不合法 / SSRF 拦截 / 邀请码或兑换码无效 | `400` / `422` | `VALIDATION_FAILED` / `SSRF_BLOCKED` / `CODE_INVALID` |
| 资源不存在 | `404` | `NOT_FOUND` |
| 唯一键冲突 / 兑换码已被核销 | `409` | `CONFLICT_ALREADY_USED` |
| 乐观锁 `expectedVersion` 不匹配 | `412` | `CONFLICT_STALE_VERSION` |
| 触发速率限制 | `429` | `RATE_LIMITED`（必带 `Retry-After: <seconds>` 头） |
| 内部错误 | `500` | `INTERNAL_ERROR` |
| 上游不可用 | `502` | `UPSTREAM_ERROR` |

### 2.2 数据面错误响应（`/v1/*`，兼容 OpenAI SDK）
```json
{
  "error": {
    "message": "Insufficient wallet balance",
    "type": "insufficient_quota",
    "code": "insufficient_quota"
  }
}
```
状态码映射：无效/过期/禁用子 Key → `401 invalid_api_key`；模型不在白名单 → `403 model_not_allowed`；余额 `<= 0` 或超子 Key 配额上限 → `402` 或 `429 insufficient_quota`（采用 OpenAI 标准 `429` + `type: "insufficient_quota"`，与 RPM 限流 `429` + `type: "rate_limit_exceeded"` + `Retry-After` 区分）；全部候选上游失败 → `502 upstream_error`。

---

## 3. SQLite 表结构基线 (`migrations/0001_init_schema.sql`)

所有金额统一为 `i64` 纳美元（`$1.00 = 1_000_000_000`），所有时间戳统一为 `i64` UTC 毫秒（`*_ms`）：

1. `users`: `id TEXT PK`, `email TEXT NOT NULL UNIQUE COLLATE NOCASE`, `display_name TEXT NOT NULL`, `password_hash TEXT NOT NULL`, `role TEXT NOT NULL CHECK (role IN ('admin','user'))`, `status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','disabled'))`, `balance_nano_usd INTEGER NOT NULL DEFAULT 0`, `created_at_ms INTEGER NOT NULL`, `updated_at_ms INTEGER NOT NULL`.
2. `sessions`: `id TEXT PK` (SHA-256 hex of raw cookie token), `user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE`, `csrf_token TEXT NOT NULL`, `expires_at_ms INTEGER NOT NULL`, `created_at_ms INTEGER NOT NULL`.
3. `invite_codes`: `code TEXT PK`, `note TEXT NOT NULL DEFAULT ''`, `created_by TEXT NOT NULL REFERENCES users(id)`, `used_by TEXT REFERENCES users(id)`, `used_at_ms INTEGER`, `expires_at_ms INTEGER`, `created_at_ms INTEGER NOT NULL`.
4. `redemption_codes`: `code TEXT PK`, `amount_nano_usd INTEGER NOT NULL CHECK (amount_nano_usd > 0)`, `batch_tag TEXT NOT NULL DEFAULT ''`, `created_by TEXT NOT NULL REFERENCES users(id)`, `redeemed_by TEXT REFERENCES users(id)`, `redeemed_at_ms INTEGER`, `expires_at_ms INTEGER`, `created_at_ms INTEGER NOT NULL`.
5. `wallet_ledger`: `id TEXT PK`, `user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE`, `kind TEXT NOT NULL CHECK (kind IN ('redeem','admin_adjust','usage_charge'))`, `delta_nano_usd INTEGER NOT NULL`, `balance_after_nano_usd INTEGER NOT NULL`, `ref_id TEXT`, `note TEXT NOT NULL DEFAULT ''`, `created_at_ms INTEGER NOT NULL`. Index: `(user_id, created_at_ms DESC, id DESC)`.
6. `virtual_keys`: `id TEXT PK`, `user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE`, `name TEXT NOT NULL`, `key_hash TEXT NOT NULL UNIQUE`, `key_mask TEXT NOT NULL`, `enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0,1))`, `rpm_limit INTEGER NOT NULL DEFAULT 60 CHECK (rpm_limit BETWEEN 1 AND 10000)`, `quota_limit_nano_usd INTEGER CHECK (quota_limit_nano_usd IS NULL OR quota_limit_nano_usd >= 0)`, `quota_used_nano_usd INTEGER NOT NULL DEFAULT 0 CHECK (quota_used_nano_usd >= 0)`, `allowed_models_json TEXT NOT NULL DEFAULT '[]'`, `expires_at_ms INTEGER`, `version INTEGER NOT NULL DEFAULT 1`, `last_used_at_ms INTEGER`, `created_at_ms INTEGER NOT NULL`, `updated_at_ms INTEGER NOT NULL`. Index: `(user_id, created_at_ms DESC)`.
7. `channels`: `id TEXT PK`, `name TEXT NOT NULL`, `base_url TEXT NOT NULL`, `priority INTEGER NOT NULL DEFAULT 1`（越小优先级越高：`1` 为 P1 主力，`2` 为 P2 备选）, `weight INTEGER NOT NULL DEFAULT 100 CHECK (weight BETWEEN 1 AND 1000)`, `enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0,1))`, `model_map_json TEXT NOT NULL DEFAULT '{}'`, `timeout_ms INTEGER NOT NULL DEFAULT 30000 CHECK (timeout_ms BETWEEN 1000 AND 300000)`, `version INTEGER NOT NULL DEFAULT 1`, `created_at_ms INTEGER NOT NULL`, `updated_at_ms INTEGER NOT NULL`.
8. `channel_keys`: `id TEXT PK`, `channel_id TEXT NOT NULL REFERENCES channels(id) ON DELETE CASCADE`, `label TEXT NOT NULL DEFAULT ''`, `key_ciphertext BLOB NOT NULL`, `key_mask TEXT NOT NULL`, `enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0,1))`, `cooldown_until_ms INTEGER`, `consecutive_failures INTEGER NOT NULL DEFAULT 0`, `last_error TEXT`, `last_used_at_ms INTEGER`, `created_at_ms INTEGER NOT NULL`. Index: `(channel_id)`.
9. `model_pricings`: `model_id TEXT PK`, `display_name TEXT NOT NULL`, `input_nano_per_1m INTEGER NOT NULL CHECK (input_nano_per_1m >= 0)`, `output_nano_per_1m INTEGER NOT NULL CHECK (output_nano_per_1m >= 0)`, `enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0,1))`, `updated_at_ms INTEGER NOT NULL`.
10. `usage_logs`（严禁任何 prompt/completion 文本列）: `id TEXT PK`, `request_id TEXT NOT NULL`, `user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE`, `virtual_key_id TEXT REFERENCES virtual_keys(id) ON DELETE SET NULL`, `virtual_key_mask TEXT NOT NULL`, `channel_id TEXT`, `channel_name TEXT`, `model TEXT NOT NULL`, `is_stream INTEGER NOT NULL DEFAULT 0 CHECK (is_stream IN (0,1))`, `status_code INTEGER NOT NULL`, `error_code TEXT`, `prompt_tokens INTEGER NOT NULL DEFAULT 0`, `completion_tokens INTEGER NOT NULL DEFAULT 0`, `is_estimated_usage INTEGER NOT NULL DEFAULT 0 CHECK (is_estimated_usage IN (0,1))`, `cost_nano_usd INTEGER NOT NULL DEFAULT 0`, `ttft_ms INTEGER`, `duration_ms INTEGER NOT NULL`, `failover_attempts INTEGER NOT NULL DEFAULT 0`, `created_at_ms INTEGER NOT NULL`. Indexes: `(user_id, created_at_ms DESC, id DESC)`, `(created_at_ms DESC, id DESC)`.

### 3.1 Slice 8 增量迁移 (`migrations/0002_slice8_cache_pricing_and_channel_caps.sql`)
- `channels`: 新增 `inject_include_usage INTEGER NOT NULL DEFAULT 1 CHECK (inject_include_usage IN (0, 1))`（控制流式请求是否自动注入 `stream_options.include_usage`）。
- `model_pricings`: 新增 `cached_input_nano_per_1m INTEGER CHECK (cached_input_nano_per_1m IS NULL OR cached_input_nano_per_1m >= 0)`（可选 Prompt Caching 命中输入百万 Token 折扣单价，`NULL` 时回退按 `input_nano_per_1m` 计费）。
- `usage_logs`: 新增 `cached_tokens INTEGER NOT NULL DEFAULT 0 CHECK (cached_tokens >= 0)`（记录单次请求上游回报并钳制不超过 `prompt_tokens` 的缓存命中 Token 数）。

---

## 4. 管控面 REST / SSE 接口 DTO 清单 (`{ADMIN_PATH}/api/*`)

### Slice 1：认证与首屏合一 (`auth`)
- `GET /api/bootstrap`
  - 未登录返回 `401 SESSION_EXPIRED`。
  - 已登录返回 `200`：
    ```ts
    interface BootstrapResponse {
      serverNowMs: number;
      session: {
        userId: string;
        email: string;
        displayName: string;
        role: "admin" | "user";
        csrfToken: string;
      };
      summary: {
        balanceNanoUsd: number;
        todaySpendNanoUsd: number;
        todayRequests: number;
        activeKeysCount: number;
        healthyChannelsCount: number; // 普通用户用于侧栏服务健康点展示 (>0 为健康)
      };
      availableModels: Array<{
        modelId: string;
        displayName: string;
        inputNanoPer1m: number;
        cachedInputNanoPer1m: number | null;
        outputNanoPer1m: number;
      }>;
    }
    ```
- `POST /api/auth/login`
  - Req: `{ email: string; password: string }`
  - Res `200`: 同 `BootstrapResponse`（写 `Set-Cookie: pilot_session=...`）
  - 错密：`401 INVALID_CREDENTIALS`
- `POST /api/auth/register`
  - Req: `{ email: string; displayName: string; password: string; inviteCode: string }`
  - Res `201`: 同 `BootstrapResponse`（单写事务原子校验并消费一次性 `inviteCode`、创建用户、建立会话）
- `POST /api/auth/logout`
  - Res `204` 空体（删服务端 session 行并清 Cookie）

### Slice 2：钱包、兑换码与管理员租户治理 (`billing`)
- `GET /api/wallet/overview`
  - Res `200`:
    ```ts
    interface WalletOverviewResponse {
      serverNowMs: number;
      balanceNanoUsd: number;
      totalRedeemedNanoUsd: number;
      spend24hNanoUsd: number;
      buckets: Array<{
        bucketStartMs: number;
        label: string; // e.g. "12-01" or "14:00"
        spendNanoUsd: number;
        requests: number;
        failedRequests: number;
      }>; // 固定最近 14 桶供像素柱状图渲染
      ledger: Array<{
        id: string;
        kind: "redeem" | "admin_adjust" | "usage_charge";
        deltaNanoUsd: number;
        balanceAfterNanoUsd: number;
        refId: string | null;
        note: string;
        createdAtMs: number;
      }>;
    }
    ```
- `POST /api/wallet/redeem`
  - Req: `{ code: string }`
  - Res `200`: `{ serverNowMs: number; redeemedNanoUsd: number; balanceNanoUsd: number; ledgerItem: LedgerEntry }`
  - 已核销返回 `409 CONFLICT_ALREADY_USED`；不存在/过期返回 `400 CODE_INVALID`。
- `GET /api/admin/tenants`
  - Res `200`: `{ serverNowMs: number; users: AdminUserDto[]; inviteCodes: InviteCodeDto[]; redemptionCodes: RedemptionCodeDto[] }`
- `POST /api/admin/tenants/users/{id}/adjust-balance`
  - Req: `{ deltaNanoUsd: number; note: string }`
  - Res `200`: `{ serverNowMs: number; user: AdminUserDto }`
- `PATCH /api/admin/tenants/users/{id}/status`
  - Req: `{ status: "active" | "disabled" }`（禁止管理员禁用自己）
  - Res `200`: `{ serverNowMs: number; user: AdminUserDto }`
- `POST /api/admin/codes/invites`
  - Req: `{ count: number; note?: string; expiresInDays?: number }`（`count` 1..50）
  - Res `201`: `{ serverNowMs: number; codes: InviteCodeDto[] }`
- `POST /api/admin/codes/redemptions`
  - Req: `{ count: number; amountNanoUsd: number; batchTag?: string; expiresInDays?: number }`（`count` 1..50）
  - Res `201`: `{ serverNowMs: number; codes: RedemptionCodeDto[] }`

### Slice 3：虚拟子 Key 生命周期 (`keys`)
- `GET /api/keys`
  - Res `200`: `{ serverNowMs: number; keys: VirtualKeyDto[] }`
    ```ts
    interface VirtualKeyDto {
      id: string;
      name: string;
      keyMask: string; // e.g. "sk-pilot-7f3a...9c1d"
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
    ```
- `POST /api/keys`
  - Req: `{ name: string; rpmLimit: number; quotaLimitNanoUsd: number | null; allowedModels: string[]; expiresAtMs: number | null }`
  - Res `201`: `{ serverNowMs: number; key: VirtualKeyDto; plaintextKey: string }`（**唯一一次返回 `plaintextKey`**）
- `PATCH /api/keys/{id}`
  - Req: `{ expectedVersion: number; name?: string; enabled?: boolean; rpmLimit?: number; quotaLimitNanoUsd?: number | null; allowedModels?: string[]; expiresAtMs?: number | null }`
  - Res `200`: `{ serverNowMs: number; key: VirtualKeyDto }`
  - 版本失配返回 `412 CONFLICT_STALE_VERSION`（附带最新实体在错误详情或重拉接口对齐）。
- `DELETE /api/keys/{id}`
  - Res `204` 严格空体（0 字节）。

### Slice 4：上游渠道、号池与模型定价 (`channels`)
- `GET /api/admin/channels`
  - Res `200`: `{ serverNowMs: number; channels: ChannelDto[] }`
    ```ts
    interface ChannelKeyDto {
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
    interface ChannelDto {
      id: string;
      name: string;
      baseUrl: string;
      priority: number;
      weight: number;
      enabled: boolean;
      injectIncludeUsage: boolean;
      modelMap: Record<string, string>; // logicalModel -> upstreamModel
      timeoutMs: number;
      version: number;
      keys: ChannelKeyDto[];
      createdAtMs: number;
      updatedAtMs: number;
    }
    ```
- `POST /api/admin/channels`
  - Req: `{ name: string; baseUrl: string; priority: number; weight: number; enabled?: boolean; injectIncludeUsage?: boolean; modelMap: Record<string, string>; timeoutMs?: number; initialKeys?: Array<{ label: string; secret: string }> }`
  - Res `201`: `{ serverNowMs: number; channel: ChannelDto }`（强制经 `ssrf::validate_upstream_url` 校验）
- `PATCH /api/admin/channels/{id}`
  - Req: `{ expectedVersion: number; name?: string; baseUrl?: string; priority?: number; weight?: number; enabled?: boolean; injectIncludeUsage?: boolean; modelMap?: Record<string, string>; timeoutMs?: number }`
  - Res `200`: `{ serverNowMs: number; channel: ChannelDto }`（`412` 乐观锁保护）
- `DELETE /api/admin/channels/{id}` -> `204` 空体
- `POST /api/admin/channels/{id}/keys`
  - Req: `{ label: string; secret: string }` -> Res `201`: `{ serverNowMs: number; key: ChannelKeyDto }`
- `POST /api/admin/channels/{id}/keys/{keyId}/clear-cooldown`
  - Res `200`: `{ serverNowMs: number; key: ChannelKeyDto }`
- `PATCH /api/admin/channels/{id}/keys/{keyId}`
  - Req: `{ enabled?: boolean; label?: string; secret?: string }`（`secret` 为空串或省略时保留原加密密钥不变） -> Res `200`: `{ serverNowMs: number; key: ChannelKeyDto }`
- `DELETE /api/admin/channels/{id}/keys/{keyId}` -> `204` 空体
- `GET /api/admin/pricings`
  - Res `200`: `{ serverNowMs: number; pricings: ModelPricingDto[] }`
- `PUT /api/admin/pricings/{modelId}`
  - Req: `{ displayName: string; inputNanoPer1m: number; cachedInputNanoPer1m?: number | null; outputNanoPer1m: number; enabled: boolean }`
  - Res `200`: `{ serverNowMs: number; pricing: ModelPricingDto }`
- `DELETE /api/admin/pricings/{modelId}` -> `204` 空体

### Slice 6：7 态流式调试台、键集游标日志与 1Hz 实时监控 (`observability`)
- `POST /api/playground/completions`（SSE 流，`Content-Type: text/event-stream`，`Cache-Control: no-cache, no-transform`，`X-Accel-Buffering: no`，`15s` `: ping`）
  - Req:
    ```ts
    interface PlaygroundRequest {
      virtualKeyId?: string; // 校验归属当前登录用户，二选一
      rawApiKey?: string;    // 或直接粘贴刚生成的 sk-pilot-...
      model: string;
      messages: Array<{ role: "system" | "user" | "assistant"; content: string }>;
      maxTokens?: number;
      temperature?: number;
      stream?: boolean; // 默认 true
    }
    ```
  - SSE 帧契约：
    - `event: meta` -> `data: {"requestId":"...","serverNowMs":...,"model":"...","keyMask":"..."}`
    - `event: delta` -> `data: {"content":"...","reasoning":"..."}`
    - `event: done` -> `data: {"ttftMs":120,"durationMs":850,"promptTokens":24,"cachedTokens":12,"completionTokens":68,"isEstimatedUsage":false,"costNanoUsd":45600,"tps":79.9,"balanceAfterNanoUsd":...}`
    - `event: error` -> `data: {"code":"RATE_LIMITED","message":"...","status":429,"retryAfterSec":12}`
- `GET /api/logs`
  - Query: `limit` (1..100, default 50), `cursor` (`"{createdAtMs}:{id}"`), `q` (匹配模型或子 Key 掩码或 requestId), `status` (`"all" | "ok" | "error"`), `model`, `scope` (`"mine" | "all"`，仅管理员可传 `"all"`)
  - Res `200`: `{ serverNowMs: number; items: UsageLogDto[]; nextCursor: string | null }`
- `GET /api/admin/live/sse`（管理员专属 SSE）
  - 首包发 `event: meta`（含最近 30 秒 1Hz 桶快照 `buckets` 与最近 20 条脱敏事件 `recentEvents`）；
  - 每次代理完成或每秒汇总推送 `event: tick` / `event: request`；
  - 每 `15s` 发送 `: ping\n\n` 心跳；停机时发送 `event: done` 闭合。

---

## 5. 前端架构规划表（L1 `fluid-console-architecture` 对齐）

### A. 数据源与缓存
| 数据源 | 获取方式 | 刷新间隔 | 共用视图 | 写后更新方式 |
|---|---|---|---|---|
| `GET /api/bootstrap` | 首屏 1 RTT 聚合 + 轮询 | 默认 `15s`（可调 `0/5/15/30s`） | 常驻壳层、总览、Playground 模型下拉 | 登录/注册直接 `setQueryData`，充值/建 Key 后 `invalidateQueries` |
| `GET /api/wallet/overview` | 共享缓存 + 轮询 | 随壳层轮询 | 总览与钱包 | 核销成功后立即合并更新余额与流水 |
| `GET /api/keys` | 共享缓存 + 轮询 | 随壳层轮询 | 我的 API Keys、Playground 凭据选择器 | 启停按 ID 乐观更新（防在途轮询冲回）；新建/编辑/吊销失效重拉 |
| `GET /api/logs` | 游标查询 + `keepPreviousData` | 随壳层轮询（仅首屏无游标页） | 调用明细日志 | Playground 跑完后自动失效首屏日志 |
| `GET /api/admin/channels` & `/pricings` & `/tenants` | 共享缓存 + 轮询 | 随壳层轮询 | 对应管理端视图 | 按 ID 局部忙碌 + 乐观更新 / 失效重拉 |
| `GET /api/admin/live/sse` | 受控 SSE + `rAF` 合帧 | 实时（`15s` 心跳，`37.5s` 看门狗） | 实时流量监控 | 环形缓冲上限 `2000` 条，1Hz 零强制重排像素柱图 |

### B–H 核心架构护栏
- **切页双 `0ms`**：TanStack Router 代码定义静态路由树（**禁 `React.lazy` / `lazyRouteComponent` / `<Outlet>` 瞬时 `<Suspense>`**）+ Vite 8 `rolldownOptions.output.codeSplitting: false` 单包构建 + 导航统一使用原生 `<Link>`。
- **四态铁律**：`[data-skeleton]` 仅在 `data === undefined && isPending` 出现；一旦有缓存数据，后台刷新与局部报错绝不闪回骨架屏。
- **浮层退场保活**：所有 `Sheet` / `Dialog` / `AlertDialog` 将 `{ open }` 与 `{ entityId / snapshot }` 分离存储，关闭只置 `open = false`，杜绝 200ms 退场动画闪空。
- **快捷键守卫**：`Ctrl/Cmd + K` 唤醒顶部 `14%` 锚定命令面板；`/` 聚焦当前页搜索框；数字键 `1–8` 切换侧栏主导航；当焦点处于输入控件或存在打开态模态浮层时，无修饰键快捷键一律放行。
- **6 类有状态 Mock 场景（Vite `configureServer` 中间件，零 `window.fetch` 猴子补丁，业务代码零 `if (isMock)`）**：通过请求头或查询参数 / `POST /__mock/scenario`（或 URL `?__scenario=` Cookie）切换 `default | empty | filtered-empty | dense | degraded | offline | session-expired`。
