# ARCHITECTURE.md — Pilot Gate 系统拓扑、模块边界与架构决策记录

> 本文件描述仓库的稳定宏观结构、依赖方向与刻意为之的工程取舍（ADR）。修改模块划分、核心表结构或跨层协议时必须同步更新本文件；禁止在此记录易腐烂的具体行号。

---

## 1. 系统鸟瞰与双平面隔离

Pilot Gate 在单一进程与端口上同时承载两个物理隔离的 HTTP 平面：

```mermaid
flowchart LR
    Client["OpenAI SDK / 下游应用"] -->|"Bearer sk-pilot-..."| DataPlane["数据面 /v1/*"]
    Browser["管理员 / 租户浏览器"] -->|"HttpOnly Cookie (Path=/console) + CSP Nonce"| ControlPlane["管控面 /console/*"]
    DataPlane --> Guard["SHA-256 鉴权 + Governor RPM + 两级余额预检"]
    Guard --> Router["优先级 -> 权重 -> 号池轮询 (首包前 429/5xx 故障切换)"]
    Router --> Upstream["外部 OpenAI 兼容端点 / --dev 进程内 mock://"]
    Upstream -->|"流结束后 <5ms BEGIN IMMEDIATE"| WriterPool["SQLite 单写池 (max_conns=1)"]
    ControlPlane --> ReaderPool["SQLite 多读池 (query_only=ON)"]
    ControlPlane --> WriterPool
    WriterPool -->|"脱敏事件摘要"| LiveBus["tokio::sync::broadcast -> 管理端 1Hz SSE"]
```

- **数据面（`/v1/models`, `/v1/chat/completions`）**：仅认 `Authorization: Bearer sk-pilot-...`，不读取 Cookie，免疫跨站请求伪造。
- **管控面（`{ADMIN_PATH}/*`，默认 `/console`）**：托管单包内嵌 SPA 静态资源与 `{ADMIN_PATH}/api/*` 接口，会话 Cookie 的 `Path` 严格收敛于 `{ADMIN_PATH}`，写操作强制执行 `Origin`（缺失时降级校验 `Referer`）对 `Host` 同源与 `X-CSRF-Token` 双重校验，并统一注入防点击劫持与禁索引安全响应头（`X-Frame-Options: DENY`、`Referrer-Policy: no-referrer`、`X-Robots-Tag: noindex, nofollow`）。

---

## 2. 目录拓扑与模块职责（中型全栈・垂直特性切片）

```text
pilot-gate/
├── AGENTS.md                      # 常驻工程红线与验证命令路由卡
├── ARCHITECTURE.md                # 本文件：架构鸟瞰图、依赖边界与 ADR
├── PLANS.md                       # 跨会话垂直切片实施账本与验收勾选表
├── Cargo.toml                     # Rust Edition 2024 单包配置（含 [lints] 反 unwrap/unsafe 门禁）
├── build.rs                       # 前端产物变更监控钩子（防 rust-embed 增量编译缓存陈旧资源）
├── rust-toolchain.toml            # 固定稳定工具链及 rustfmt/clippy 组件
├── .editorconfig / .gitignore     # 跨平台 LF 换行锁与防敏感文件误提交基线
├── .env.example                   # 生产态必填环境变量契约示例
├── scripts/
│   └── verify.ps1                 # 全栈确定性一键验收门禁脚本
├── migrations/                    # sqlx 顺序只读 SQLite 迁移脚本
├── src/
│   ├── main.rs                    # 唯一入口：强类型配置校验、双池建立、信号监听与优雅停机
│   ├── app.rs                     # 路由总装（含 GET / 动态引导）、RequestId 作用域 / Trace / 安全响应头中间件
│   ├── shared/                    # 零业务反向依赖的深模块底座（严禁建杂糅 utils/）
│   │   ├── config.rs              # clap CLI + Env 解析与生产 Fail-closed 校验
│   │   ├── db.rs                  # SQLite 六项 PRAGMA、多读池与单写池封装
│   │   ├── crypto.rs              # Argon2id、AES-256-GCM、SHA-256 与密钥掩码
│   │   ├── error.rs               # 对偶前端 L1 的错误信封（含 serverNowMs 时钟校准字段）
│   │   ├── money.rs               # i64/i128 纳美元向上取整算术与断流兜底 Token 估算
│   │   ├── ssrf.rs                # 上游 URL 预检与 reqwest 连接层 SsrfSafeDnsResolver（防 DNS 重绑定 TOCTOU）
│   │   └── embedded_spa.rs        # rust-embed 托管、双斜杠归一化、全局 __CSP_NONCE__ 注入与防穿越/防吞 404
│   └── features/                  # 垂直业务切片（内聚领域纯函数 + SQL + Handler）
│       ├── auth/                  # 邀请码开户、会话 Cookie、CSRF 守卫、/api/bootstrap 首屏合一
│       ├── billing/               # 钱包账本、兑换码原子核销、管理员调额、分桶统计
│       ├── keys/                  # 虚拟子 Key 生命周期、乐观锁 version、governor 内存限流
│       ├── channels/              # 渠道与加密 Key 号池、模型单价目录、选路与冷却熔断状态机
│       ├── proxy/                 # /v1 转发、include_usage 注入、首包前重试、mock:// 仿真器
│       └── observability/         # 键集游标日志、Playground 对偶流、管理端 15s 心跳实时 SSE
├── tests/                         # 真实 SQLite 并发事务、代理全链路与对抗式安全审计集成测试（slice0..slice7）
├── docs/
│   ├── spec.md                    # 业务与安全需求规格基线
│   ├── contracts.md               # 前后端与有状态 Mock 唯一协议契约
│   └── tech-stack.md              # 技术栈选型与架构取舍表
└── web/                           # React 19 + Vite 8 (Rolldown) + Tailwind v4 + sunset-paper-ui
    ├── scripts/contrast.py        # 74 组浅/深色 WCAG AA 自动审计脚本
    ├── src/
    │   ├── styles/theme.css       # 落日暖纸静态令牌 + 克制触感动效变量
    │   ├── components/            # ui/ (Radix 原语重绘)、motifs/ (像素落日/进度条/柱图)、shell/
    │   ├── shared/                # API 请求封装、时钟偏移校准、mock/ (按域模块化的有状态开发 Mock)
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

每张数据库表的 SQL 读写语句**严格归属唯一一个业务切片**；跨切片读取或在同一 `BEGIN IMMEDIATE` 写事务内联动更新（传入 `&mut SqliteConnection`）时，必须调用归属模块在 `mod.rs` 暴露的 `pub(crate)` 窄函数，**严禁跨模块直写对方私有表的 SQL**：

| SQLite 表 | 唯一归属切片 | 跨切片暴露的典型 `pub(crate)` 窄契约 |
|---|---|---|
| `users` | `features/auth` | 会话身份提取器、账户状态/余额预检、管理端用户列表与事务内余额原子增减 |
| `sessions` | `features/auth` | Cookie 会话签发/校验/吊销、CSRF Token 验证（完全内部封装，不外泄表细节） |
| `invite_codes` | `features/auth` | 注册事务内原子核销邀请码、管理端批量签发与列表查询 |
| `redemption_codes` | `features/billing` | 兑换码 `BEGIN IMMEDIATE` 原子核销、管理端批量签发与核销追踪 |
| `wallet_ledger` | `features/billing` | 账本流水查询、分桶统计聚合、事务内追加充值/调额/代理消费流水 |
| `virtual_keys` | `features/keys` | `sk-pilot-...` SHA-256 鉴权预检、按 Key `governor` RPM 限流、归属校验、事务内累加 `quota_used_nano_usd` |
| `channels` | `features/channels` | 优先级→权重健康选路快照、健康渠道计数（供 `/api/bootstrap`） |
| `channel_keys` | `features/channels` | 上游密钥解密借用（仅限 `proxy` 出站瞬间）、`429/5xx` 退避冷却标记与成功复位 |
| `model_pricings` | `features/channels` | 活跃模型目录与百万 Token 定价查询（供 `/api/bootstrap`、`/v1/models` 与 `proxy` 结算） |
| `usage_logs` | `features/observability` | 事务内脱敏调用日志写入、实时监控 `broadcast` 推送、键集游标分页查询与今日汇总统计 |

---

## 3. 核心架构决策记录（Key Decisions / Mini-ADRs）

> **警告后续维护者与 AI 智能体**：以下设计均为权衡后的刻意决策，**严禁按通用套路“顺手重构”回常规做法**。

| 编号 | 决策结论 | 为什么刻意这么做（拒绝的替代方案及原因） |
|---|---|---|
| **ADR-01** | **Vite 8 单包同步构建（`rolldownOptions.output.codeSplitting: false`），禁路由懒加载** | 后端执行无 `'self'` 的严格 `script-src 'nonce-{random}'` CSP；ES 动态 `import("./chunk.js")` 无法自动继承入口脚本 nonce 会被浏览器直接拦截，且总包 `< 1MB` 的工具面板同步直引可换取切页 `0ms` 零骨架闪烁。 |
| **ADR-02** | **准入余额预检 + 流结束后原子实扣（不做 `max_tokens` 预冻结）** | 大多数 OpenAI 兼容客户端不传 `max_tokens`，若按模型上下文上限（128k+）预冻结会导致小余额正常请求被误拒；改为准入核验余额 `> 0`，流结束后毫秒级扣减，若单次轻微穿透至 `<= 0` 则立即阻断后续新请求。 |
| **ADR-03** | **仅在流式首包（TTFT）刷出前执行跨 Key / 跨渠道自动故障切换** | 一旦已向客户端发出 HTTP `200 text/event-stream` 及部分 chunk，中途静默拼接另一模型的上下文会产生语义错乱的数据损坏；首包后中断统一闭合流并按已吐出内容估算结算。 |
| **ADR-04** | **SQLite 物理拆分为多连接只读池 + `max_connections(1)` 单写池（`BEGIN IMMEDIATE`）** | 即便开启 WAL，SQLite 同一时刻也只有一个写者；默认的 `DEFERRED` 事务先读后写升级锁时会绕过 `busy_timeout` 瞬抛 `SQLITE_BUSY`。应用层单写池排队 + 事务外完成网络/加密计算可彻底消灭锁库。 |
| **ADR-05** | **`shadcn/ui` 显式锁定 `--base radix` 而非 2026 默认 Base UI** | 本项目锁定的 L3 视觉系统 `sunset-paper-ui` 提供的精确组件重绘配方基于 Radix `asChild` 与 `data-[state=*]` 选择器；锁定 `--base radix` 可实现零漂移原样落地。 |
| **ADR-06** | **纯 SVG 整数网格像素图表替代重型第三方图表库** | 契合落日暖纸整数像素美学，包体积近乎为零，无首帧宽高闪烁，无运行时动态 `<style>` 或 `eval` 违反严格 CSP，且天然满足 1Hz 零强制重排性能指标。 |
