# PLANS.md — Pilot Gate 跨会话垂直切片实施账本

> 本文件是仓库内的进度唯一真相源（System of Record）。任何新会话或子智能体接手时，从第一个未勾选 `[ ]` 的 Slice 开始按序推进，严禁跳步或省略红绿 TDD / 门禁验证。详细设计片段与 L1 前端架构规划表见 [`docs/spec.md`](./docs/spec.md) 与 [`ARCHITECTURE.md`](./ARCHITECTURE.md)。

---

## 阶段总览与完成状态

- [x] **阶段 1–2：需求规格与架构设计**
  - [x] 澄清全部业务、多租户计费、安全与视觉边界（沉淀于 `docs/spec.md`）
  - [x] 技术栈选型与官方 API 核验（沉淀于 `docs/tech-stack.md`）
  - [x] 中型垂直切片定档与仓库级工程规范（沉淀于 `AGENTS.md`、`ARCHITECTURE.md`）
  - [x] 垂直切片拆解与验收清单规划
- [x] **阶段 3：前后端对偶受控实现（Slice 0 – Slice 6）**
- [x] **阶段 5–6：全栈门禁终验与安全审查收口（Slice 7）**
- [x] **阶段 7：v0.2 生产运行态加固、开源容器化与兼容扩展（Slice 8）**

---

## 阶段 3–6 垂直切片执行清单

### [x] Slice 0：工程脚手架、硬护栏配置、严格 CSP 内嵌底座与 Phase 0 Showcase 陈列页
- **目标**：建立零警告可编译前后端骨架、确定性门禁脚本、SQLite 双池迁移底座与双主题 8 区视觉陈列页基线。
- **交付项**：
  - [x] 仓库卫生基线：`.gitignore`、`.editorconfig`（强制 LF + UTF-8）、`.env.example`、`rust-toolchain.toml`、`scripts/verify.ps1`。
  - [x] 官方 CLI 初始化：`cargo init --bin --name pilot-gate --edition 2024 .`（配 `[lints]` 禁生产 `unsafe` / `unwrap_used`）与 `npm create vite@latest web -- --template react-ts` + `npx shadcn@latest init --yes --base radix`（TS 开启 `noUncheckedIndexedAccess`）。
  - [x] 数据库与共享底座（红绿 TDD）：`migrations/0001_init_schema.sql`、`src/shared/config.rs`（Fail-closed vs `--dev`）、`src/shared/db.rs`（六项 PRAGMA + 多读单写双池）、`src/shared/error.rs`（带 `serverNowMs` 对偶错误体）、`src/shared/embedded_spa.rs`（`/console` 子路径重写 + 全局 `__CSP_NONCE__` 替换 + 防路径穿越）及 `main.rs` 优雅停机。
  - [x] 前端底座与有状态 Mock：复制 `sunset-paper-ui` 与 `tactile-console-motion` 令牌/字体/`PixelMeter` 资产，运行 `contrast.py` 74 组全绿；配置 Vite 8 `rolldownOptions.output.inlineDynamicImports: true` 与 `configureServer` 有状态 Mock 中间件（覆盖 `empty / filtered-empty / dense / degraded / offline / session-expired` 6 态）。
  - [x] Phase 0 Showcase 门禁：实现开发态 `/__showcase` 8 区陈列页，在真浏览器完成浅色（暖纸）与深色（暖黑）双主题截图目检，0 报错过审后再进入 Slice 1。

### [x] Slice 1：密码学原语、定点计费纯函数与多租户准入闭环（Auth + Shell）
- **目标**：打通安全凭证加解密、纳美元定点算术、凭邀请码开户登录会话与常驻控制台壳层。
- **交付项**：
  - [x] 后端红绿 TDD：`src/shared/crypto.rs`（Argon2id、AES-256-GCM、SHA-256、安全掩码）、`src/shared/money.rs`（`i128` 向上取整防 1-Token 零费率漏洞、字节兜底估算）、`src/features/auth/`（初始管理员引导、邀请码原子注册、`401 INVALID_CREDENTIALS` vs `SESSION_EXPIRED`、`Path=/console` Cookie、CSRF 同源 + Token 校验、`GET /api/bootstrap` `1 RTT` 聚合接口）。
  - [x] 前端对偶实现：登录/邀请码注册页（左侧深色主视觉区配大号 `PixelSunset 16/11/3` + `LogoTile`，右侧暖纸表单）、常驻 `AppShell`（左缘三色像素选中标、窄屏抽屉、轮询控制器、主题无闪同步、焦点感知快捷键守卫、顶部 `14%` 锚定 `CommandDialog`）。

### [x] Slice 2：钱包账本、兑换码原子核销与租户券码治理（Wallet + Admin Tenants）
- **目标**：实现零双花风险的余额充值账本与管理员租户/邀请码/兑换码治理闭环。
- **交付项**：
  - [x] 后端红绿 TDD：`src/features/billing/`（写池 `BEGIN IMMEDIATE` 兑换码并发原子核销、账本流水、分桶消费统计、管理员批量签发邀请码/兑换码与手动调额）。
  - [x] 前端对偶实现：用户「总览与钱包」页（主余额卡右上唯一角落 `PixelSunset 9/8/2`、32 格 `SunsetPixelMeter`、纯 SVG `PixelBars` 趋势图、一键兑换核销）与管理端「租户与券码治理」页。

### [x] Slice 3：虚拟子 Key 签发、乐观锁配置与 GCRA 速率限流（Virtual Sub-Keys）
- **目标**：支持租户自助签发单次明文展示的 `sk-pilot-...` 子 Key，管控配额上限、模型白名单、过期时间与每分钟限速。
- **交付项**：
  - [x] 后端红绿 TDD：`src/features/keys/`（创建仅单次返回明文、租户归属防越权 IDOR、`expectedVersion` 乐观锁 `412 CONFLICT_STALE_VERSION`、`204` 空体吊销、`governor` 按 Key RPM 限流配 `Retry-After`）。
  - [x] 前端对偶实现：「我的 API Keys」视图（单次明文复制弹窗含非 HTTPS 剪贴板降级、有上限时显 16 格行内 `SunsetPixelMeter`、右侧编辑抽屉含脏表单三联反馈 + `412` 冲突对比 + 半输入数字安全草稿 + 禁用原因键盘/触屏可达）。

### [x] Slice 4：上游渠道、多 Key 号池调度器、模型单价与 SSRF 防线（Channels + Pricing）
- **目标**：托管加密上游密钥池与模型百万 Token 定价，实现优先级/权重选路与冷却熔断状态机。
- **交付项**：
  - [x] 后端红绿 TDD：`src/shared/ssrf.rs`（拦截回环/私网/云元数据 IP，支持 `--allow-private-upstream` 显式放行内网但永久封禁 `169.254.169.254`）、`src/features/channels/`（上游 Key AES-256-GCM 落库与响应脱敏、模型单价 CRUD、按优先级→权重→健康 Key 轮询选路及 `429/5xx` 退避冷却纯函数状态机）。
  - [x] 前端对偶实现：管理端「上游渠道与号池」视图（抽屉退场保活防闪空、冷却状态徽标与一键解封）及「模型定价目录」视图。

### [x] Slice 5：OpenAI 兼容流式代理、首包前故障切换与进程内 `mock://` 上游（Data Plane）
- **目标**：跑通 `/v1/models` 与 `/v1/chat/completions` 流式/非流式高可用转发及流后毫秒级实扣。
- **交付项**：
  - [x] 后端红绿 TDD：`src/features/proxy/mock_upstream.rs`（`--dev`/测试态确定性模拟正常吐字、慢 TTFT、`429` 号池切换、`500` 跨渠道容错、无 `usage` 断流）与 `src/features/proxy/mod.rs`（无锁准入预检、`include_usage` 自动注入、首包前最多 3 次候选切换、首包后零攒包 SSE 透传、客户端断连 `Drop` 即刻中止上游、流结束后 `<5ms` `BEGIN IMMEDIATE` 原子扣减余额与广播实时事件）。

### [x] Slice 6：7 态在线流式调试台、游标明细日志与管理端 1Hz 实时监控 SSE
- **目标**：补齐前后端对偶受控 SSE 契约、在线流式验证工作台与键集游标日志审计。
- **交付项**：
  - [x] 后端红绿 TDD：`src/features/observability/`（`(created_at_ms, id)` 键集游标日志查询零 Prompt 落盘、`POST /api/playground/completions` 四帧受控流、`GET /api/admin/live/sse` 带 `15s` `: ping` 心跳与停机 `done` 闭合）。
  - [x] 前端对偶实现：L2 **7 态在线流式调试台 `PlaygroundPage`**（`rAF` 合帧、静默 `AbortController` 零 `AbortError`、TTFT/TPS/实扣摘要、结构化调用代码预览）、吸顶表头 + IME 安全 URL 搜索的 `LogsPage`、带 `37.5s` 心跳看门狗与 `1Hz` 零强制重排像素吞吐图的 `LiveTrafficPage`。

### [x] Slice 7：全栈门禁总检与安全审查收口
- **目标**：凭真实终端与真机浏览器全量证据完成双门禁验收与安全审查。
- **交付项**：
  - [x] Vitest 有状态 Mock 契约测试全绿 + `scripts/verify.ps1` 全绿（核实 `web/dist/assets` 严格单 JS / 单 CSS）。
  - [x] Playwright + `@axe-core/playwright` 跑通浅/深独立 `BrowserContext` × `1440×900` / `390×844` × 6 类界面态 + 打开态浮层无障碍扫描 + 跨轮询零 `[data-skeleton]` 闪回 + 真实 Rust 后端 `/console` 严格 `nonce` CSP 与路径穿越 `404` 终验（全程 `0` 报错）。
  - [x] 完成变更爆炸半径与安全红线复核，核对 `AGENTS.md` / `ARCHITECTURE.md` 一致性并完成最终交付。

### [x] Slice 8：运行态纵深加固、开源容器化交付、Prompt Caching 折扣计费与 `/v1/embeddings`（v0.2）
- **目标**：在不破坏 7 条核心硬不变量的前提下，分 3 个独立阶段补齐多连接并发软水位线、受信任反代真实 IP、单次 DNS 解析、定时 SQLite 小批清理、MIT 开源容器化与 CI 流水线，以及 Prompt Caching 折扣计费、渠道级 `include_usage` 兼容开关与 `/v1/embeddings` 数据面端点。
- **交付项**：
  - [x] Stage 1 运行态安全加固：`UserInFlightLimiter` 在途并发上限与多并发软水位线（结算事务提交后 RAII 释放）、`/v1/*` 局部无凭据 `CorsLayer`、`--trusted-proxies` CIDR 真实客户端 IP 提取、连接层单次解析 `SsrfSafeDnsResolver`（消除应用层二次 DNS 查询）、后台 `LIMIT 500` 定期清理过期 `sessions` 与超期 `usage_logs`（永久保留 `wallet_ledger`）。
  - [x] Stage 2 开源与容器化基建：MIT `LICENSE`、中英双语快速上手 `README.md`、三阶段 `Dockerfile`（`distroless/cc-debian12:nonroot` `65532` 运行 + `/data` 权限对齐）、`docker-compose.yml`、纯 LF `scripts/verify.sh` + `.gitattributes`、GitHub Actions `verify-linux` / `verify-windows` 双平台 CI。
  - [x] Stage 3 协议与计费增量扩展（`0002` 迁移 + 前后端对偶）：`migrations/0002_slice8_cache_pricing_and_channel_caps.sql`、Prompt Caching 命中输入独立向上取整折扣算术（兼容 OpenAI / DeepSeek / 聚合网关缓存字段）、渠道级 `inject_include_usage` 流式兼容开关、`POST /v1/embeddings` 转发与定点计费、前端类型/有状态 Mock/管理端与日志调试台 UI 对偶更新，以及全套 `scripts/verify.ps1` + Playwright 双主题双视口 E2E 终验。
