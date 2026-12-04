# AGENTS.md — Pilot Gate 工作区常驻工程红线与路由卡

**Pilot Gate (`pilot-gate`)**：单二进制全栈内嵌（Rust Edition 2024 + React 19）的轻量化 OpenAI 兼容 LLM 网关与多租户虚拟子 Key（`sk-pilot-...`）分发自服务平台。

## 1. 必读文档路由（按需加载，勿全量盲读）

- **当前实施进度与垂直切片清单**：[`PLANS.md`](./PLANS.md)（每次开工前先看当前 Slice，每完成一个 Slice 立即勾选）
- **模块拓扑、数据流与架构决策（ADR）**：[`ARCHITECTURE.md`](./ARCHITECTURE.md)（新增/调整模块边界前必读并同步更新）
- **业务与安全需求基线**：[`docs/spec.md`](./docs/spec.md)
- **全栈协议与表结构契约**：[`docs/contracts.md`](./docs/contracts.md)
- **技术栈版本与 2026 避坑表**：[`docs/tech-stack.md`](./docs/tech-stack.md)

## 2. 工程分层与质量基线

- **后端与 SQLite / TDD**：错误码与 SSE 心跳对偶契约、出站超时与优雅停机、密钥脱敏、SQLite 四联 PRAGMA、红绿 TDD 纪律。
- **前端控制台五层基线**：
  - 交互与缓存架构：双 0ms 切页、四态判定、轮询治理、按 ID 乐观更新与 SSE 背压。
  - 密度与微交互：缺失值显 `—` 禁 `NaN`、禁用按钮原因可达、脏表单三联反馈、半输入数字草稿与 7 态流式调试台。
  - 视觉系统：落日暖纸像素风（暖纸浅色 + 暖黑深色双主题，74 组 WCAG AA 对比度全绿）。
  - 触感动效：克制缓动、防轮询重播、`prefers-reduced-motion` 适配与 1Hz 实时图表零强制重排。
  - 交付与 QA：开发态 `/__showcase` 陈列页、有状态 Mock、严格单包 CSP Nonce 托管与 Playwright + Axe 双主题双视口验收。
- **排障与收口门禁**：单假设定位根因、变更爆炸半径与安全扫描（鉴权/CSRF/SSRF/脱敏）及全量门禁实测取证。

## 3. 确定性验证命令

```powershell
# 一键全栈门禁（Slice 0 落地后作为统一收口入口）
powershell -ExecutionPolicy Bypass -File scripts/verify.ps1

# 分项快速验证
python web/scripts/contrast.py web/src/styles/theme.css   # L3 双主题 74 组 WCAG AA 对比度
npm --prefix web run typecheck                            # 前端严格类型检查
npm --prefix web run test -- --run                        # 前端纯函数与有状态 Mock 契约单测
npm --prefix web run build                                # Vite 8 Rolldown 单包生产构建
cargo clippy --all-targets -- -D warnings                 # Rust 静态检查（生产代码禁 unwrap/unsafe）
cargo test                                                # Rust 单元、SQLite 并发事务与代理流式测试
npm --prefix web exec playwright test                     # 双主题 × 双视口 × 6 态 + Axe 无障碍 E2E
```

## 4. 本项目不可妥协的 7 条硬不变量

1. **定点整数向上取整计费**：一切金额以 `i64` 纳美元（`1 USD = 1_000_000_000`）存储；单次消耗按 `i128` 算术 `ceil(tokens * price_per_1m / 1_000_000)` 向上取整（付费模型至少扣 `1 nano-USD`），严禁使用 `f64` 计算余额。
2. **SQLite 多读单写与零慢 I/O 事务**：强制开启 `WAL + busy_timeout(5000) + synchronous(NORMAL) + foreign_keys(ON)`；读走 `query_only=ON` 多连接池，写走 `max_connections(1)` 单写池 + `BEGIN IMMEDIATE`；**严禁在开启事务期间发起上游 HTTP 请求或执行 Argon2 哈希**。
3. **严格 CSP Nonce 单包内嵌契约**：控制台默认挂载于 `/console`（可配），使用 Vite 8 `rolldownOptions.output.inlineDynamicImports: true` 保持单 JS/CSS 产物，响应头强制纯 `script-src 'nonce-{random}'`（**严禁加 `'self'` 或使用路由懒加载拆包**），并对 HTML 中全部 `__CSP_NONCE__` 全量替换。
4. **密钥与隐私零泄露**：下游子 Key 明文仅在 `201 Created` 返回一次，落库仅存 `SHA-256` 与掩码；上游真实 Key 必须经 `AES-256-GCM` 加密落库且接口全程脱敏；调用日志仅存元数据，**严禁落库用户 Prompt 与补全正文**。
5. **默认安全闭合（Fail-closed & SSRF）**：生产态缺 `PILOT_MASTER_KEY` 或初始管理员凭证必须立即报错退出；上游 `base_url` 默认拦截回环、私有网段与 `169.254.169.254`（仅 `--allow-private-upstream` 放行局域网，`mock://` 仅限 `--dev` 或测试态）。
6. **编译器反偷懒护栏**：Rust 生产代码禁止 `unsafe` 与裸 `.unwrap()` / `.expect()`（必须走 `?` 与结构化 `ApiError`）；TypeScript 开启 `strict` 与 `noUncheckedIndexedAccess`，零 `any`、零 `dangerouslySetInnerHTML`。
7. **开发顺序纪律**：后端业务逻辑与路由必须先跑红测试（Verify RED）再写最小实现跑绿（Verify GREEN）；前端必须在 Phase 0 `/__showcase` 陈列页双主题目检通过后再写业务页面。

## 5. 模块化品味原则（深模块与关注点分离，不设机械行数硬门禁）

- **同轴内聚（鼓励深模块）**：服务同一概念、共同演化的核心逻辑允许在一个模块内写透写扎实；严禁设置死板的文件行数脚本拦截，也严禁为追求短文件切香肠式拆出空转转发壳或阉割交互细节。
- **异轴分离（按变化原因自然分家）**：当单个文件混入多种正交职责（如纯领域算法、SQL 持久化、HTTP DTO/路由，或主视图编排、独立复杂浮层、请求缓存钩子、多域仿真种子）时，按变化轴自然拆分：
  - **Rust 切片（`src/features/<domain>/`）**：`mod.rs` 作为唯一窄门面（仅导出路由与跨模块必需的 `pub(crate)` 契约），内部按需拆为私有子模块（如 `domain.rs`、`repo.rs`、`http.rs`），内部实现默认私有或 `pub(super)`，禁随手全标 `pub`；严格遵守 [`ARCHITECTURE.md`](./ARCHITECTURE.md) 的 SQLite 表单一归属矩阵，跨切片协作走窄函数（事务协作传 `&mut SqliteConnection`），严禁跨模块直写对方私有表 SQL。
  - **前端切片（`web/src/features/<domain>/`）**：主视图编排、独立复杂浮层（`Sheet` / `Dialog`）、数据查询变更钩子与纯计算模型按职责分文件组织；跨 `features/*` 严禁深层直接引用对方内部私有子文件。
