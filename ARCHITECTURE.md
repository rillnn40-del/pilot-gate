# ARCHITECTURE.md — Pilot Gate 系统拓扑、模块边界与架构决策记录

> 本文件描述仓库的稳定宏观结构、依赖方向、跨层协议契约与刻意为之的工程取舍（ADR）。修改模块划分、核心表结构或跨层协议时必须同步更新本文件；禁止在此记录易腐烂的具体行号。

---

## 1. 系统鸟瞰与双平面隔离

Pilot Gate 在单一进程与端口上同时承载两个物理隔离的 HTTP 平面：

```mermaid
flowchart LR
    Client["OpenAI / Anthropic SDK / CLI"] -->|"Bearer 或 x-api-key (sk-pilot-...)"| DataPlane["数据面 /v1/*"]
    Browser["管理员 / 租户浏览器"] -->|"HttpOnly Cookie (Path=/console) + CSP Nonce"| ControlPlane["管控面 /console/*"]
    DataPlane --> Guard["SHA-256 鉴权 + Governor RPM + 预估输入成本与在途并发预检"]
    Guard --> Router["按协议隔离 -> 优先级 -> 权重 -> 号池轮询 (首包前故障切换)"]
    Router --> Upstream["OpenAI / Anthropic 上游端点 (直连/受控代理双池) / --dev mock://"]
    Upstream -->|"流结束后 <5ms BEGIN IMMEDIATE"| WriterPool["SQLite 单写池 (max_conns=1)"]
    ControlPlane --> ReaderPool["SQLite 多读池 (query_only=ON)"]
    ControlPlane --> WriterPool
    WriterPool -->|"脱敏事件摘要"| LiveBus["tokio::sync::broadcast -> 管理端实时 SSE"]
```

- **数据面（`/v1/models`, `/v1/chat/completions`, `/v1/responses`, `/v1/embeddings`, `/v1/messages`, `/v1/messages/count_tokens`）**：同时支持 `Authorization: Bearer sk-pilot-...` 与 `x-api-key: sk-pilot-...`，忽略一切 Cookie，免疫跨站请求伪造；仅在 `/v1` 子树内局部挂载无凭据（禁止 `allow_credentials(true)`）的 `CorsLayer`（放行 `authorization`, `content-type`, `x-api-key`, `anthropic-version`, `anthropic-beta`），绝不外溢至管控面。不做跨协议有损 AST 互转，按渠道 `upstream_protocol` 严格同构选路。
- **管控面（`{ADMIN_PATH}/*`，默认 `/console`）**：托管单包内嵌 SPA 静态资源与 `{ADMIN_PATH}/api/*` 接口，会话 Cookie（`pilot_session`）的 `Path` 严格收敛于 `{ADMIN_PATH}`，写操作强制执行 `Origin`（缺失时降级校验 `Referer`）对 `Host` 同源与常量时间 `X-CSRF-Token` 双重校验，并统一注入防点击劫持与禁索引安全响应头（`X-Frame-Options: DENY`、`Referrer-Policy: no-referrer`、`X-Robots-Tag: noindex, nofollow`）。

---

## 2. 目录拓扑与模块职责（中型全栈・垂直特性切片）

```text
pilot-gate/
├── README.md                      # 生产部署指南、快速上手与运行参数手册
├── ARCHITECTURE.md                # 本文件：架构鸟瞰图、单表归属、跨层协议契约与 ADR
├── AGENTS.md                      # 常驻工程红线与确定性验证命令路由卡
├── Cargo.toml                     # Rust Edition 2024 单包配置（含 [lints] 反 unwrap/unsafe 门禁）
├── build.rs                       # 前端产物变更监控钩子（防 rust-embed 增量编译缓存陈旧资源）
├── rust-toolchain.toml            # 固定稳定工具链及 rustfmt/clippy 组件
├── LICENSE                        # MIT 开源许可证
├── Dockerfile / docker-compose.yml # 三阶段 distroless:nonroot (65532) 容器化构建与编排
├── .github/workflows/ci.yml       # Linux + Windows 双平台自动化门禁与 Playwright 终验流水线
├── .editorconfig / .gitattributes # 跨平台 LF 换行锁（强制 *.sh 纯 LF）与 .gitignore 基线
├── .env.example                   # 生产态环境变量契约示例
├── scripts/
│   ├── verify.ps1                 # Windows PowerShell 10 步全栈一键验收门禁脚本
│   └── verify.sh                  # Linux / macOS POSIX 10 步全栈一键验收门禁脚本
├── migrations/                    # SQLite 表结构唯一真相源（0001 基线 + 0002 缓存折扣 + 0003 双协议与运维扩展）
├── src/
│   ├── main.rs                    # 唯一入口：强类型配置校验、直连/受控代理双池建立、后台维护、优雅停机排空
│   ├── app.rs                     # 路由总装（/v1 局部 CORS + /console 严格同源）、RequestId / 安全头与限时结算排空
│   ├── shared/                    # 零业务反向依赖的深模块底座（严禁建杂糅 utils/）
│   │   ├── config.rs              # clap CLI + Env 解析、受控出站代理 URL、受信任反代 CIDR 与并发/日志保留期校验
│   │   ├── db.rs                  # SQLite 六项 PRAGMA、多读池与单写池及内嵌迁移封装
│   │   ├── crypto.rs              # Argon2id、AES-256-GCM、SHA-256 与密钥掩码
│   │   ├── error.rs               # 管控面错误信封（含 serverNowMs）与 OpenAI / Anthropic 原生错误信封映射
│   │   ├── money.rs               # i64/i128 纳美元向上取整算术、Prompt Caching 折扣分拆与断流兜底估算
│   │   ├── ssrf.rs                # 同步 URL/字面量 IP 预检 + reqwest 连接层 SsrfSafeDnsResolver（含容器代理主机名放行）
│   │   └── embedded_spa.rs        # rust-embed 托管、双斜杠归一化、全局 __CSP_NONCE__ 注入与防穿越/防吞 404
│   └── features/                  # 垂直业务切片（内聚领域纯函数 + SQL + Handler）
│       ├── auth/                  # 邀请码开户与作废、Turnstile 登录/注册人机验签、改密/重置、真实 IP 限流、Cookie/CSRF 与过期会话清理
│       ├── billing/               # 钱包账本（永久保留）、兑换码核销与作废、管理员调额、有界租户汇总与分桶统计
│       ├── keys/                  # 虚拟子 Key 生命周期、乐观锁、governor RPM 限流与预估输入成本在途并发守卫
│       ├── channels/              # 双协议渠道（含代理开关、连通性探测与模型发现）、加密号池、模型目录与三档精细选路
│       ├── proxy/                 # OpenAI (/chat/completions, /responses, /embeddings) + Anthropic (/messages, /count_tokens) 原生透传计费
│       └── observability/         # 键集游标日志（含 cached_tokens 与超期小批清理）、双协议 Playground 对偶流、实时 SSE
├── tests/                         # 真实 SQLite 并发事务、代理全链路、运行态加固与增量迁移集成测试
└── web/                           # React 19 + Vite 8 (Rolldown) + Tailwind v4 + sunset-paper-ui
    ├── scripts/contrast.py        # 74 组浅/深色 WCAG AA 自动审计脚本
    ├── src/
    │   ├── styles/theme.css       # 落日暖纸静态令牌 + 克制触感动效变量
    │   ├── components/            # ui/ (Radix 原语重绘)、motifs/ (像素落日/进度条/柱图)、shell/
    │   ├── shared/                # API 请求封装、types.ts 契约类型、时钟偏移校准、mock/ (有状态开发 Mock)
    │   └── features/              # showcase / auth / overview / keys / playground / logs / admin
    └── e2e/                       # Playwright + @axe-core/playwright 多主题双视口 6 态终验
```

### 依赖单向铁律与模块化品味原则

1. **单向依赖**：`features/*` 可以依赖 `shared/*`，**`shared/*` 严禁反向引用任何 `features/*`**。
2. **同轴内聚（深模块优先，不设机械行数门禁）**：共同演化的同一核心概念允许在一个模块内完整闭环，拒绝为凑短文件拆出空转三层样板（`Controller -> Service -> Repository`）或碎片浅模块。
3. **异轴分离与窄门面封装**：
   - **Rust 业务切片（`src/features/<domain>/`）**：以 `mod.rs` 作为唯一窄门面（仅导出 `router()` 与跨切片必需的 `pub(crate)` 窄函数/类型）；当切片内同时包含正交职责时，内部自然拆分为私有子模块（如 `domain.rs` 纯函数计算与状态机、`repo.rs` 单表族 SQL 读写、`http.rs` 请求响应 DTO 与 Axum Handler），子模块与内部项默认保持私有或 `pub(super)`，不随手标 `pub`。
   - **前端业务切片（`web/src/features/<domain>/`）**：主页面骨架、独立复杂浮层（如编辑 `Sheet`、单次明文 `Dialog`、危险确认框）、TanStack Query 查询/变更钩子与纯领域计算函数按关注点分文件组织；跨 `features/*` 严禁深层直接 `import` 对方内部私有子文件（共享契约下沉至 `shared/` 或通过切片门面导出）。

### SQLite 表单一归属矩阵（Single-Owner Table Mapping）

每张数据库表（完整 DDL 以 [`migrations/`](./migrations) 为唯一真相源）的 SQL 读写语句**严格归属唯一一个业务切片**；跨切片读取或在同一 `BEGIN IMMEDIATE` 写事务内联动更新（传入 `&mut SqliteConnection`）时，必须调用归属模块在 `mod.rs` 暴露的 `pub(crate)` 窄函数，**严禁跨模块直写对方私有表的 SQL**：

| SQLite 表 | 唯一归属切片 | 跨切片暴露的典型 `pub(crate)` 窄契约 |
|---|---|---|
| `users` | `features/auth` | 会话身份提取器、账户状态/余额预检、管理端用户列表与事务内余额原子增减 |
| `sessions` | `features/auth` | Cookie 会话签发/校验/吊销、CSRF Token 验证、后台定时 `LIMIT 500` 过期会话清理 |
| `invite_codes` | `features/auth` | 注册事务内原子核销邀请码、管理端批量签发与列表查询 |
| `redemption_codes` | `features/billing` | 兑换码 `BEGIN IMMEDIATE` 原子核销、管理端批量签发与核销追踪 |
| `wallet_ledger` | `features/billing` | 账本流水查询、分桶统计聚合、事务内追加充值/调额/代理消费流水（永久保留，禁自动清理） |
| `virtual_keys` | `features/keys` | `sk-pilot-...` SHA-256 鉴权预检、按 Key `governor` RPM 限流、按租户在途并发软水位线守卫、事务内累加 `quota_used_nano_usd` |
| `channels` | `features/channels` | 优先级→权重健康选路快照（含 `inject_include_usage` 开关）、健康渠道计数（供 `/api/bootstrap`） |
| `channel_keys` | `features/channels` | 上游密钥解密借用（仅限 `proxy` 出站瞬间）、`429/5xx` 退避冷却标记与成功复位 |
| `model_pricings` | `features/channels` | 活跃模型目录与百万 Token 标准/缓存命中折扣定价查询（供 `/api/bootstrap`、`/v1/models` 与 `proxy` 结算） |
| `usage_logs` | `features/observability` | 事务内脱敏调用日志写入（含 `cached_tokens`）、实时监控 `broadcast` 推送、键集游标分页查询、今日汇总与超期小批清理 |

---

## 3. 核心跨层协议契约（CSP、错误信封与受控 SSE）

前后端 DTO 详细字段以 Rust `src/features/*/http.rs` 与前端 [`web/src/shared/types.ts`](./web/src/shared/types.ts)（JSON 统一 `camelCase`，Vitest 契约测试强校验对齐）为真相源，跨层固定遵守以下四项协议不变量：

1. **严格 Nonce CSP 与 HTML 模板注入**：
   - 管控面 HTML 每次请求生成 16 字节高熵 Base64 Nonce，默认下发 `Content-Security-Policy: default-src 'self'; script-src 'nonce-{NONCE}'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'`；仅当成对配置 Cloudflare Turnstile 时，额外放行 `https://challenges.cloudflare.com`（`script-src` 仍禁 `'self'`，并增设 `frame-src https://challenges.cloudflare.com`）。
   - 渲染时先按 `__CSP_NONCE__` 切段再执行单遍替换（重写 `./assets/` → `{ADMIN_PATH}/assets/`、`__ADMIN_PATH__` → `{ADMIN_PATH}`、`__SITE_NAME__` → HTML 转义后的站点名、`__TURNSTILE_SITE_KEY__` → Site Key，杜绝占位符二次替换），按请求拼接全部随机 Nonce；未知 `{ADMIN_PATH}/api/*` 路径一律返回结构化 `404` JSON，绝不回退为 SPA HTML。
2. **双平面对偶错误信封**：
   - **管控面（`{ADMIN_PATH}/api/*`）**：统一返回 `{ "error": { "code", "message", "requestId", "fields"?: {...} }, "serverNowMs": ... }`；严格区分 `401 INVALID_CREDENTIALS`（错密原地提示）与 `401 SESSION_EXPIRED`（会话失效集中收场），人机验证缺失/失败（生产态强验 `action` 与请求 `Host` 匹配的 `hostname`）返回 `400 CAPTCHA_REQUIRED` / `400 CAPTCHA_FAILED`，验签上游单总超时、超长读体或故障按 Fail-closed 返回 `503 CAPTCHA_UNAVAILABLE`（注册遇 `503` 不扣减 IP 限流配额），乐观锁版本冲突返回 `412 CONFLICT_STALE_VERSION`，限流返回 `429 RATE_LIMITED` + `Retry-After` 秒级头。
   - **数据面（`/v1/*`）**：OpenAI 路由返回 `{ "error": { "message", "type", "code" } }`，`/v1/messages*` 路由返回 Anthropic SDK 标准 `{ "type": "error", "error": { "type", "message" } }`（限流均携带 `Retry-After`）。
3. **受控 SSE 四帧与心跳看门狗契约**：
   - `POST {ADMIN_PATH}/api/playground/completions` 按序发送扁平 JSON 帧 `event: meta` → `event: delta` → `event: done`（或异常时 `event: error`）。
   - `GET {ADMIN_PATH}/api/admin/live/sse` 首包发 `event: meta`（含最近 30s 桶快照与最近脱敏事件），随后推送 `event: tick` / `event: request`，每 `15s` 发送 `: ping\n\n` 心跳（前端配 `37.5s` 看门狗自动重连），优雅停机时发 `event: done` 闭合。
4. **前端流式控制台护栏**：
   - `[data-skeleton]` 仅在首次无缓存（`data === undefined && isPending`）时出现，后台轮询与局部报错绝不闪回骨架屏；浮层将 `open` 与实体快照分离以保障 `200ms` 退场动画不闪空。

---

## 4. 核心架构决策记录（Key Decisions / Mini-ADRs）

> **警告后续维护者与 AI 智能体**：以下设计均为权衡后的刻意决策，**严禁按通用套路“顺手重构”回常规做法**。

| 编号 | 决策结论 | 为什么刻意这么做（拒绝的替代方案及原因） |
|---|---|---|
| **ADR-01** | **Vite 8 单包同步构建（`rolldownOptions.output.codeSplitting: false`），禁路由懒加载** | 后端执行无 `'self'` 的严格 `script-src 'nonce-{random}'` CSP；ES 动态 `import("./chunk.js")` 无法自动继承入口脚本 nonce 会被浏览器直接拦截，且总包约 `1 MB`（gzip `~331 kB`）的工具面板同步直引可换取切页 `0ms` 零骨架闪烁。 |
| **ADR-02** | **单包及在途预估输入成本守卫 + 并发软水位线 + 流结束后限时排空原子实扣** | 大多数客户端不传 `max_tokens`，按模型上下文上限预冻结会误拒小余额请求，但完全不测算输入体积又会被单包长上下文以极小余额透支；因此在准入时累加在途预估输入成本并在多并发下叠加软水位预留，流结束后在 `< 5ms` `BEGIN IMMEDIATE` 内原子扣减（停机时由 `SettlementTracker` 最长等待 `10s` 排空落账）。 |
| **ADR-03** | **仅在流式首包（TTFT）刷出前执行跨 Key / 跨渠道自动故障切换** | 一旦已向客户端发出 HTTP `200 text/event-stream` 及部分 chunk，中途静默拼接另一模型的上下文会产生语义错乱的数据损坏；首包后中断统一闭合流并按已吐出内容估算结算。 |
| **ADR-04** | **SQLite 物理拆分为多连接只读池 + `max_connections(1)` 单写池（`BEGIN IMMEDIATE`）** | 即便开启 WAL，SQLite 同一时刻也只有一个写者；默认的 `DEFERRED` 事务先读后写升级锁时会绕过 `busy_timeout` 瞬抛 `SQLITE_BUSY`。应用层单写池排队 + 事务外完成网络/加密计算可彻底消灭锁库。 |
| **ADR-05** | **`shadcn/ui` 显式锁定 `--base radix` 而非 2026 默认 Base UI** | 本项目锁定的 L3 视觉系统 `sunset-paper-ui` 提供的精确组件重绘配方基于 Radix `asChild` 与 `data-[state=*]` 选择器；锁定 `--base radix` 可实现零漂移原样落地。 |
| **ADR-06** | **纯 SVG 整数网格像素图表替代重型第三方图表库** | 契合落日暖纸整数像素美学，包体积近乎为零，无首帧宽高闪烁，无运行时动态 `<style>` 或 `eval` 违反严格 CSP，且天然满足 1Hz 零强制重排性能指标。 |
