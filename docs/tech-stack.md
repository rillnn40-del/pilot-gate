# 技术栈选型决策简表 (`tech-stack.md`)

> 推荐构建环境：Rust（Edition 2024，MSRV 1.94+）、Node.js 20+ / npm 10+、Python 3.10+（仅用于静态对比度检查脚本）。

**场景定档：轻量双角色多租户（Admin + User 自服务，禁重型 RBAC 引擎） × 单机 Rust 二进制严格 CSP Nonce 内嵌同步整包托管（总包 `< 1MB`，禁碎片化路由懒加载）**

---

## 1. 主推方案（现代性与生产可靠性最优解）

### 后端与数据层（Rust Edition 2024）

| 层级 / 模块 | 选型（2026 稳定大版本） | 一句话理由（现代性 + 可靠性依据） | 省掉的自造轮子代码 |
|---|---|---|---|
| Web 框架与 SSE | `axum 0.8` + `tower-http 0.7` + `axum-extra 0.12` | Tokio 官方生态标准，原生支持 `axum::serve(...).with_graceful_shutdown(...)`、`Sse` `KeepAlive` 心跳（默认 15s）与类型化 `CookieJar` | 手写 HTTP 路由分发、SSE 定时心跳帧协程、Graceful Shutdown 排空与 `Set-Cookie` 属性拼接 |
| SQLite 持久化与迁移 | `sqlx 0.9`（`runtime-tokio`, `sqlite`, `migrate`） | 纯异步多读单写双连接池、四联 `PRAGMA`（`WAL`、`busy_timeout(5s)`、`synchronous(NORMAL)`、`foreign_keys(true)`）与内嵌顺序迁移，配合真实内存 SQLite 红绿集成测试锁死 SQL 正确性（零编译期 `.db` / `.sqlx` 耦合） | 手写 schema 版本表与迁移器、手工管理连接生命周期及 SQL 参数防注入绑定 |
| 上游流式代理客户端 | `reqwest 0.13`（`rustls-no-provider` + `rustls` `ring`, `stream`, `json`） | 纯 Rust TLS 异步 HTTP 客户端（免系统 OpenSSL 与 `cmake`/`nasm` 依赖），连接池复用、连接层 `SsrfSafeDnsResolver` 防重绑定，配合零拷贝 `Bytes` 透传与 `256 KiB` 有界单行 SSE 扫描器（防无换行超长帧 OOM） | 手搓 chunked 传输解码、HTTP/2 多路连接池管理与取消传播 |
| 速率限流（子 Key RPM） | `governor 0.10` | 基于工业级 `governor` GCRA 原语构建按子 Key 独立动态配额桶（支持 `1..=10000` RPM 在线热更新与 `10,000` 桶容量淘汰上限，返回精确 `Retry-After` 等待秒数） | 手写易出现并发竞态与内存泄漏的动态配额令牌桶算法 |
| 密码学与凭证保护 | `argon2 0.6` + `aes-gcm 0.11` + `sha2 0.11` + `rand 0.9` | RustCrypto 官方审计套件，分别负责用户密码 Argon2id 哈希、上游真实 Key AES-256-GCM 认证加密及子 Key SHA-256 摘要 | 自研脆弱加盐哈希、缺乏完整性校验的分组加密与弱随机令牌生成 |
| 配置校验与静态内嵌 | `clap 4.6`（`derive`, `env`）+ `rust-embed 8.14` + `mime_guess 2` | 单一结构体同时声明 CLI 参数与环境变量强类型解析；编译期将 `web/dist/` 内嵌进二进制并在开发态直读磁盘 | 散落各处的 `std::env::var` 解析样板、手写静态文件打包脚本与 MIME 映射表 |
| 结构化可观测性 | `tracing 0.1` + `tracing-subscriber 0.3`（`env-filter`, `json`） | 异步 Span 上下文追踪标准，轻松注入 `requestId` 并集中拦截脱敏字段 | 手搓异步上下文日志前缀拼接 |

### 前端控制台与质检层（React + TypeScript）

| 层级 / 模块 | 选型（2026 稳定大版本） | 一句话理由（现代性 + 可靠性依据） | 省掉的自造轮子代码 |
|---|---|---|---|
| 构建底座与样式引擎 | `React 19` + `Vite 8`（Rolldown）+ `Tailwind CSS v4`（`@tailwindcss/vite`） | Vite 8 Rust Rolldown 极速单包构建（`rolldownOptions.output.codeSplitting: false`），Tailwind v4 零 JS 配置文件直载 `sunset-paper-ui` CSS 变量 | 手写 PostCSS/Webpack 配置、CSP Nonce 标签注入插件（Vite 原生 `html.cspNonce`） |
| 无障碍交互原语与图标 | `shadcn/ui`（CLI v4 `--base radix`）+ `lucide-react` | 与 `sunset-paper-ui` 的 Radix 重绘配方 100% 字节级兼容，自带焦点陷阱、键盘导航与 ARIA 语义 | 手搓 Dialog/Sheet/Select/Command 焦点管理、遮罩滚动锁与无障碍键盘交互 |
| 服务端缓存与轮询治理 | `@tanstack/react-query v5` | 原生落实 L1 共享缓存切页 `0ms`、`refetchOnWindowFocus: false`、后台标签页暂停轮询与按 ID 局部乐观更新 | 手搓全局 Store 请求去重、轮询定时器启停与过期缓存失效逻辑 |
| 同步路由与 URL 状态 | `@tanstack/react-router v1`（代码定义静态路由树） | 100% 类型安全 `<Link>` 与 URL `SearchParams` 解析，代码静态直引天然杜绝动态 chunk 破坏严格 CSP Nonce | 手写 `history.pushState` 监听与易失步的 URL 查询串解析器（免额外引入 `nuqs`） |
| 表单与协议校验 | `react-hook-form v7` + 零外部依赖纯函数校验器 | `react-hook-form v7` 非受控脏字段追踪（精准驱动 L2 脏表单三联反馈与 `412` 冲突恢复）+ 零外部依赖纯函数校验与 9 位小数纳美元字符串定点解析器 | 手写逐字段 `onChange` 校验状态机、脏值深比较与冗余重型 Schema 运行时开销 |
| 图表与像素母题 | `sunset-paper-ui` 内置纯 SVG 像素母题（`SunsetPixelMeter` + 像素柱状图） | 零重型第三方图表体积开销、零 `eval`/内联样式违规，100% 契合整数网格像素视觉与 1Hz 零重排更新 | 省去引入 `> 150KB` 重型图表库及其在严格 CSP 下的样式适配胶水 |
| 单元、契约与真机 QA | `Vitest` + Vite `configureServer` 有状态中间件 + `@playwright/test` + `@axe-core/playwright` | 严格 CSP 禁 Service Worker 场景下，Vite 开发中间件与 Vitest 共享同一套有状态 Mock 处理器；Playwright + Axe 覆盖双主题双视口 6 态终验 | 手搓污染业务代码的 `window.fetch` 猴子补丁与人工肉眼回归截图 |

---

## 2. 备选方案（极致同步数据层取舍）

- **`rusqlite` + `deadpool-sqlite` 替代 `sqlx`**：直接绑定底层同步 SQLite C API 并通过 `conn.interact(|c| ...)` 桥接 Tokio，适合重度依赖 SQLite 自定义 C 扩展/虚拟表的场景；但本项目查询模型清晰、未来具备平滑演进空间且 Rust Edition 2024 工具链满足 `sqlx 0.9`（MSRV `1.94+`），采用 **`sqlx` 读写双池（多读池 + `max_connections(1)` 单写池）** 代码更直观且无需双层闭包嵌套。

---

## 3. 2026 过时与不兼容避坑提示

1. **禁在 Vite 8 中沿用 `build.rollupOptions` 或已弃用的 `inlineDynamicImports`**：Vite 8 已全面切换至 Rolldown，必须使用 `build.rolldownOptions: { output: { codeSplitting: false } }`，避免弃用告警。
2. **禁安装已废弃的 `@tanstack/router-vite-plugin` 或开启路由自动拆包**：若用插件须装 `@tanstack/router-plugin` 且显式 `autoCodeSplitting: false`；本项目直接采用**代码式静态路由树（Code-Based Static Routes）**，从根源杜绝异步 chunk 违反 `script-src 'nonce-...'`（无 `'self'`）。
3. **禁裸跑 `npx shadcn@latest init` 不带 `--base`**：2026 `shadcn` CLI v4 默认初始化为 Base UI（`render` prop + `data-checked`），而 `sunset-paper-ui` 组件配方基于 Radix 原语，初始化必须显式传 `--base radix`。
4. **禁在单机双角色网关中引入 Casbin / CASL 或 Redis**：仅 `admin` 与 `user` 两级固定身份 + 单进程内嵌架构，直接用枚举提取器（`AdminUser` / `AuthUser`）+ 进程内 `governor` 限流 + `tokio::sync::broadcast` 管理端实时事件流即可，拒绝伪现代分布式升维。
5. **禁在单 SQLite 连接池上高并发盲写**：即便开启 `WAL`，SQLite 同一时刻也仅允许单写者；必须将写操作收敛至 `max_connections(1)` 的专用写池（配合 `BEGIN IMMEDIATE`），且严禁在开启事务期间发起上游 `reqwest` 网络请求。
