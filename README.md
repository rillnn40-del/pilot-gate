# Pilot Gate (`pilot-gate`)

**单二进制全栈内嵌（Rust Edition 2024 + React 19）的轻量化 OpenAI 兼容 LLM 网关与多租户虚拟子 Key（`sk-pilot-...`）分发自服务平台。**

Pilot Gate 将高性能数据面代理（`/v1/*`）与严格安全隔离的租户/管理员控制台（默认 `/console`）收敛进单一可执行文件与单机 SQLite 数据库中，无需外部 Redis、PostgreSQL 或 Nginx 静态托管即可开箱运行。

---

## 核心特性（Core Highlights）

- **单二进制零依赖交付**：基于 `rust-embed` 内嵌 Vite 8（Rolldown）单包前端资源，纯 Rust `rustls`（`ring`）TLS 栈实现零 OpenSSL 动态库依赖，可直接放入 `distroless:nonroot` 容器运行。
- **定点整数向上取整账本（Zero-Float Billing）**：全链路金额以 `i64` 纳美元（`1 USD = 1_000_000_000 nano-USD`）存储，单次计费按 `i128` 算术 `ceil(tokens * price_per_1m / 1_000_000)` 向上取整（付费模型最低扣 `1 nano-USD`），彻底杜绝 `f64` 精度漂移与 `1-Token` 零费率白嫖漏洞。
- **Prompt Caching 命中折扣计费与多端点兼容**：自动识别上游返回的缓存命中指标（兼容 OpenAI `prompt_tokens_details.cached_tokens`、DeepSeek `prompt_cache_hit_tokens` 与聚合网关 `cache_read_input_tokens`），将未命中与缓存命中输入拆分后独立向上取整计价，杜绝重复扣费；原生支持 **`POST /v1/embeddings`** 向量化转发与计费，并提供渠道级 **`injectIncludeUsage`** 兼容开关（非标上游拒收 `stream_options` 时可按渠道关闭并自动回落 UTF-8 字节数估算计费）。
- **在途并发闸门与软水位防透支（In-Flight Guard）**：内存态 `UserInFlightLimiter` 同时守护单租户最大并发流上限与在途余额/子 Key 配额软水位预留，保留小余额单发可用性的同时阻断恶意并发长流透支。
- **SQLite 多读单写双池与零慢 I/O 事务**：自动启用 `WAL + busy_timeout(5000) + synchronous(NORMAL) + foreign_keys(ON)`；读请求走 `query_only=ON` 多连接池，写事务走 `max_connections(1)` 单写池 + `< 5ms` `BEGIN IMMEDIATE`，网络转发与 Argon2id 哈希严格隔离在事务锁之外。
- **高可用号池与首包前故障切换（Pre-TTFT Failover）**：支持多渠道优先级分层、加权轮询（SWRR）与多上游 API Key 号池轮转；首包（TTFT）刷出前遇到 `429 / 5xx` 或连接超时自动跨号池/跨渠道重试并标记指数退避冷却。
- **双平面物理隔离与连接层防 SSRF**：
  - **数据面（`/v1/*`）**：仅认 `Authorization: Bearer sk-pilot-...`，忽略一切 Cookie，独立挂载浏览器 SDK 友好的无凭证 CORS。
  - **管控面（`/console/*`）**：强制每请求随机 `script-src 'nonce-{random}'` 严格 CSP、`Path=/console` `HttpOnly` 会话 Cookie、写操作同源 `Origin == Host` + 常量时间 `X-CSRF-Token` 双重校验。
  - **出站防重绑定**：内置 `SsrfSafeDnsResolver` 在每次新建 TCP 连接时拦截回环、私有网段与云元数据（`169.254.169.254` 永久封死），同时复用 HTTP Keep-Alive 热连接消除每请求重复 DNS 查询税。

---

## 明确边界声明（Explicit Non-Goals）

为保持深模块的高可靠性与可维护性，Pilot Gate **刻意不做**以下事情：

1. **不做跨厂商有损 AST 协议互转巨无霸**：数据面专注标准 OpenAI 兼容协议（`/v1/models`、`/v1/chat/completions` 与 `/v1/embeddings`），不内置 Anthropic `/v1/messages` 或 Google Gemini 原生格式与 OpenAI 流式协议之间的复杂有损翻译。
2. **绝不落盘用户 Prompt 与补全正文**：`usage_logs` 表与管理端 1Hz 实时监控流仅记录脱敏元数据（耗时、TTFT、Token 数、纳美元扣费与状态码），在数据库 Schema 层面杜绝隐私内容泄露；后台维护协程仅按保留期小批清理过期 `sessions` 与超期 `usage_logs`，**永久保留 `wallet_ledger` 财务流水链**。
3. **不绑定重型商业支付网关**：租户额度充值通过管理员签发一次性兑换码（`RDM-XXXX-XXXX`）或后台调额闭环，保持私有化与团队内部署零合规包袱。

---

## 1 分钟快速体验（Quick Start）

### 方式一：本地开发演示模式（`--dev`）

无需配置环境变量，自动使用内置开发密钥并在本地 SQLite 幂等播种演示管理员、租户账号、邀请码与 `mock://` 确定性仿真渠道：

```bash
# 1. 构建前端单包资源并编译内嵌二进制
npm --prefix web ci && npm --prefix web run build
cargo run --bin pilot-gate --features embed-assets -- --dev
```

启动后访问 `http://127.0.0.1:8080/console/`：
- 演示管理员：`admin@pilot.local` / `pilot-admin-dev`
- 演示租户：`demo@pilot.local` / `pilot-user-dev`

### 方式二：Docker Compose 生产级一键启动

```bash
cp .env.example .env
# 编辑 .env，填入 `openssl rand -base64 32` 生成的 PILOT_MASTER_KEY 及管理员强口令
docker compose up -d --build
```

### 方式三：从源码构建生产单二进制

```bash
# 1. 构建单包前端产物
npm --prefix web ci
npm --prefix web run build

# 2. 编译内嵌静态资源的 Release 单文件可执行程序
cargo build --release --locked --bin pilot-gate --features embed-assets

# 3. 注入生产密钥启动（Fail-closed：缺密钥或弱口令将立即报错拒绝监听）
export PILOT_MASTER_KEY="$(openssl rand -base64 32)"
export PILOT_ADMIN_EMAIL="admin@your-org.example"
export PILOT_ADMIN_PASSWORD="ReplaceWithStrongUniquePassword#2026"
./target/release/pilot-gate --bind-addr 127.0.0.1:8080
```

---

## 环境变量与 CLI 参数速查表

生产模式（未传 `--dev`）默认执行 **Fail-closed** 强校验：缺失主密钥、熵不足或初始无管理员时缺少引导凭证均会立即退出。

| 环境变量 | CLI 参数 | 默认值 | 说明 |
|---|---|---|---|
| `PILOT_MASTER_KEY` | `--master-key` | *生产必填* | 至少 32 字节高熵密钥（Base64 / Hex），用于上游 API Key 的 `AES-256-GCM` 落库加密 |
| `PILOT_ADMIN_EMAIL` | `--admin-email` | *首启必填* | 首次生产启动引导创建的初始管理员邮箱 |
| `PILOT_ADMIN_PASSWORD` | `--admin-password` | *首启必填* | 初始管理员口令（生产态要求至少 8 位且拒绝常见弱口令） |
| `PILOT_BIND_ADDR` | `--bind-addr` | `127.0.0.1:8080` | HTTP 监听地址（容器内默认为 `0.0.0.0:8080`） |
| `PILOT_DATABASE_URL` | `--database-url` | `sqlite://pilot-gate.db?mode=rwc` | SQLite 数据库连接串 |
| `PILOT_ADMIN_PATH` | `--admin-path` | `/console` | 管控台挂载子路径（匹配 `/[a-zA-Z0-9_-]+`，禁 `/v1`、`/healthz`） |
| `PILOT_COOKIE_SECURE` | `--cookie-secure` | 生产 `true` / 开发 `false` | 会话 Cookie 是否附加 `Secure` 属性 |
| `PILOT_ALLOW_PRIVATE_UPSTREAM` | `--allow-private-upstream` | `false` | 是否允许连接局域网/回环上游（如内网 vLLM/Ollama；`169.254.169.254` 始终封禁） |
| `PILOT_TRUSTED_PROXIES` | `--trusted-proxies` | 空（直连不信转发头） | 逗号分隔的可信反代 IP/CIDR 白名单（如 `127.0.0.1/8,10.0.0.0/8`），命中时按右起首个非可信 IP 提取真实客户端地址 |
| `PILOT_MAX_USER_INFLIGHT` | `--max-user-inflight` | `16` | 单租户最大并发在途推理请求数（合法区间 `1..=1024`） |
| `PILOT_INFLIGHT_RESERVE_NANO_USD` | `--inflight-reserve-nano-usd` | `10000000`（`\$0.01`） | 每路并发在途流软水位预留额（`0..=1_000_000_000_000` nano-USD；单发无并发时退化为 `> 0`） |
| `PILOT_LOG_RETENTION_DAYS` | `--log-retention-days` | `30` | `usage_logs` 保留天数（`0..=3650`，`0` 表示永久保留；`wallet_ledger` 永不清理） |
| `PILOT_DIST_DIR` | `--dist-dir` | 空（用内嵌产物） | 可选覆盖静态前端产物目录 |
| `PILOT_LOG_FORMAT` | — | `compact` | 日志输出格式，设为 `json` 输出结构化 JSON 日志 |

---

## 生产反向代理配置示例（SSE 流式透传 + 真实客户端 IP）

部署在 Nginx 或 Caddy 后方时，请务必**关闭代理响应缓冲**以保障 SSE 逐字低延迟透传，并配合 `--trusted-proxies 127.0.0.1/8,::1` 让登录/注册限流器精准识别真实客户端 IP（防左侧 `X-Forwarded-For` 伪造）。

### Nginx 示例

```nginx
server {
    listen 443 ssl http2;
    server_name llm.example.com;

    # ssl_certificate / ssl_certificate_key ...

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Host $http_host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Connection "";

        # 关键：禁用代理缓冲，确保 /v1/* 与调试台 SSE 首包零攒包透传
        proxy_buffering off;
        proxy_cache off;
        proxy_read_timeout 300s;
    }
}
```

### Caddy 示例

```caddyfile
llm.example.com {
    reverse_proxy 127.0.0.1:8080 {
        flush_interval -1
        transport http {
            read_timeout 300s
        }
    }
}
```

对应启动参数示例：

```bash
pilot-gate --bind-addr 127.0.0.1:8080 --trusted-proxies "127.0.0.1/8,::1"
```

---

## 确定性质量门禁与开发者文档

仓库内置 10 步全栈一键验收脚本（覆盖 74 组双主题 WCAG AA 对比度、TypeScript `strict`、`oxlint`、Vitest 有状态 Mock 单测、Vite 单包构建与 `__CSP_NONCE__` 审计、`rustfmt`、`clippy -D warnings`、内嵌资源编译与全量 SQLite/代理集成测试）：

```bash
# Linux / macOS / Git Bash
bash scripts/verify.sh

# Windows PowerShell
powershell -ExecutionPolicy Bypass -File scripts/verify.ps1

# 真实浏览器 Playwright 双主题 × 双视口 + Axe 无障碍终验
npm --prefix web exec playwright test
```

### 架构与契约文档导航

- [ARCHITECTURE.md](./ARCHITECTURE.md) — 双平面拓扑、模块边界、SQLite 单表唯一归属矩阵与核心 ADR
- [docs/spec.md](./docs/spec.md) — 业务、计费、安全与五层控制台规格基线
- [docs/contracts.md](./docs/contracts.md) — 全栈 REST / SSE 协议与 SQLite 表结构契约
- [docs/tech-stack.md](./docs/tech-stack.md) — 技术栈版本与关键工程取舍说明
- [web/README.md](./web/README.md) — 前端控制台开发、有状态 Mock 6 态预览与 E2E 指南

---

## 开源许可（License）

本项目基于 [MIT License](./LICENSE) 开源。
