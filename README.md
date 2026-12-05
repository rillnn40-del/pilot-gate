# Pilot Gate (`pilot-gate`)

**单二进制零外部依赖的轻量化多协议 LLM 网关（原生兼容 OpenAI 与 Anthropic）及多租户虚拟子 Key（`sk-pilot-...`）自服务平台。**

Pilot Gate 将多协议推理代理平面（`/v1/*`）与多租户/管理员控制台（默认 `/console`）内嵌进同一个纯静态 Rust 可执行文件与本地 SQLite 数据库中——**无需部署 Redis、PostgreSQL、Node.js 或独立静态文件服务器**，拷入单个二进制或启动单个容器即可运行，开箱即支持 **Claude Code**、**Codex CLI** 与标准 OpenAI / Anthropic 官方 SDK。

---

## 功能速览与设计边界

### 核心能力
- **原生双协议数据面与高可用号池**：原生支持 OpenAI（`GET /v1/models`、`POST /v1/chat/completions`、`POST /v1/responses`、`POST /v1/embeddings`）与 Anthropic（`POST /v1/messages`、`POST /v1/messages/count_tokens`），同时兼容 `Authorization: Bearer` 与 `x-api-key` 双鉴权头。支持多上游渠道按协议隔离及「优先级分层 → 加权轮询 → 多 Key 号池轮转」选路，首包（TTFT）发出前遇 `429 / 5xx` 或连接超时自动跨 Key / 跨渠道切换，并对客户端请求错误（如 `400 / 413 / 422`）精细免罚防误伤健康号池。
- **零浮点误差纳美元账本与双栈缓存折扣**：金额全链路采用 `i64` 纳美元（`1 USD = 1,000,000,000 nano-USD`）与 `i128` 向上取整计费；精确识别 OpenAI（含 `/v1/responses`）与 Anthropic Prompt Caching 缓存读写拆分计费，准入阶段结合预估输入成本与在途软水位守卫防止微额超支；优雅停机期间限时排空并落账在途流。
- **多租户自服务、密码治理与虚拟子 Key**：凭一次性邀请码开户、凭面额兑换码充值（支持未核销券码一键作废、个人改密与管理员重置租户密码）；租户可自助签发多把 `sk-pilot-...` 子 Key（明文仅创建时展示一次，落库仅存 `SHA-256`），独立控制额度上限、每分钟请求数（RPM）、可用模型白名单与过期时间，内置支持双协议渠道的在线流式调试台（Playground）。
- **默认安全闭合与受控出站代理**：上游真实 API Key 经 `AES-256-GCM` 加密落库且接口全程脱敏，支持渠道一键连通性探测与上游模型自动发现；数据面与管控面物理隔离（管控面强制每请求随机 Nonce CSP、`HttpOnly` Cookie 与双重 CSRF 校验）；支持进程级受控出站代理 `PILOT_OUTBOUND_PROXY`（HTTP / HTTPS / SOCKS5 / SOCKS5H）与按渠道直连分流开关，同时在连接层封死私网与云元数据（`169.254.169.254`）SSRF。

### 刻意不做（Non-Goals）
1. **不做跨协议有损 AST 互转**：OpenAI `/v1/chat/completions`、`/v1/responses`、`/v1/embeddings` 与 Anthropic `/v1/messages`、`/v1/messages/count_tokens` 各自走同协议渠道原生无损透传计费，绝不魔改或强转异构工具调用/思考块 AST。
2. **绝不落盘对话正文**：调用日志与 1Hz 实时流量监控仅记录耗时、TTFT、Token 数、扣费金额与状态码，Schema 层物理杜绝记录用户 Prompt 与模型回复内容。
3. **不绑外部支付网关**：通过管理员批量签发一次性兑换码（`RDM-XXXX-XXXX`）或后台手动调额闭环，零第三方支付合规包袱。

---

## 生产部署指南

根据基础设施习惯任选以下一种部署方式，随后挂载反向代理开启 HTTPS 即可投入生产。

### 方式一：单文件二进制 + `systemd`（最轻量推荐）

`pilot-gate` 采用纯 Rust `rustls` 与 `rust-embed` 编译，产出的单个可执行文件内含全部前端静态资源且无 OpenSSL 动态库依赖，适合直接部署在任意 Linux 云主机上。

**1. 准备二进制与配置环境文件**

从 GitHub Actions 构建产物获取（或参考文末「从源码构建」在构建机编译出）`pilot-gate` 二进制：

```bash
sudo install -m 0755 ./pilot-gate /usr/local/bin/pilot-gate
sudo mkdir -p /etc/pilot-gate /var/lib/pilot-gate

# 生成 32 字节主密钥并写入权限受限的环境变量文件
sudo tee /etc/pilot-gate/pilot-gate.env >/dev/null <<EOF
PILOT_MASTER_KEY=$(openssl rand -base64 32)
PILOT_ADMIN_EMAIL=admin@your-domain.example
PILOT_ADMIN_PASSWORD=ReplaceWithStrongPassword#2026
PILOT_BIND_ADDR=127.0.0.1:8080
PILOT_DATABASE_URL=sqlite:///var/lib/pilot-gate/pilot-gate.db?mode=rwc
PILOT_TRUSTED_PROXIES=127.0.0.1/8,::1
PILOT_LOG_FORMAT=json
EOF
sudo chmod 600 /etc/pilot-gate/pilot-gate.env
```

**2. 配置 `systemd` 守护服务并启动**

```bash
sudo tee /etc/systemd/system/pilot-gate.service >/dev/null <<'EOF'
[Unit]
Description=Pilot Gate Multi-Protocol LLM Gateway (OpenAI & Anthropic)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
DynamicUser=yes
StateDirectory=pilot-gate
WorkingDirectory=/var/lib/pilot-gate
EnvironmentFile=/etc/pilot-gate/pilot-gate.env
ExecStart=/usr/local/bin/pilot-gate
Restart=on-failure
RestartSec=3s
TimeoutStopSec=15s
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes

[Install]
WantedBy=multi-user.target
EOF

sudo systemctl daemon-reload
sudo systemctl enable --now pilot-gate
```

> **安全建议**：`PILOT_ADMIN_EMAIL` 与 `PILOT_ADMIN_PASSWORD` 仅在首次建库尚无管理员时用于引导初始化。确认首次登录成功后，可从 `/etc/pilot-gate/pilot-gate.env` 中删除这两行明文引导凭证（**切勿删除或更改 `PILOT_MASTER_KEY`**，否则已加密落库的上游渠道密钥将无法解密）。

---

### 方式二：Docker Compose 容器化部署

仓库内置三阶段构建 [Dockerfile](./Dockerfile)（运行阶段采用无 Shell 的 `gcr.io/distroless/cc-debian12:nonroot` 最小镜像，UID `65532`）与 [docker-compose.yml](./docker-compose.yml)。

```bash
# 1. 复制环境变量模板
cp .env.example .env

# 2. 编辑 .env，填入 openssl rand -base64 32 生成的 PILOT_MASTER_KEY 与初始管理员强口令
#    （默认仅绑定宿主机 127.0.0.1:8080 供反代转发，数据持久化在 Docker 命名卷 pilot_data）

# 3. 构建并后台启动
docker compose up -d --build
```

查看运行日志与健康状态：

```bash
docker compose logs -f pilot-gate
curl -fsS http://127.0.0.1:8080/healthz
```

---

### 配套 HTTPS 反向代理（Caddy / Nginx）

生产环境强烈建议通过反向代理终结 TLS，并**务必关闭代理响应缓冲**以确保 `/v1/*` 与在线调试台的 SSE 流式输出零攒包实时透传。

#### Caddy（推荐，自动签发 HTTPS 且默认适配流式刷新）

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

#### Nginx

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

        # 关键：关闭代理缓冲，保证 SSE 逐字实时流式返回
        proxy_buffering off;
        proxy_cache off;
        proxy_read_timeout 300s;
    }
}
```

> **真实客户端 IP 限流配置**：
> - 若 Caddy / Nginx 运行在宿主机并通过 `127.0.0.1:8080` 转发，设置 `PILOT_TRUSTED_PROXIES=127.0.0.1/8,::1`。
> - 若反向代理运行在另一 Docker 容器内通过容器网桥转发，将 `PILOT_TRUSTED_PROXIES` 设为对应 Docker 网段（如 `172.16.0.0/12`）。未配置时网关默认忽略一切转发头以防伪造绕过限流。

---

### 运维常见注意事项

1. **纯 HTTP 局域网测试无法保持登录？**
   生产模式默认开启 `PILOT_COOKIE_SECURE=true`，浏览器仅在 `https://` 或本机 `http://localhost` 下保存会话 Cookie。若在内网临时通过纯 HTTP IP（如 `http://192.168.1.10:8080/console/`）直连调试，需设 `PILOT_COOKIE_SECURE=false`。
2. **连接本机或内网推理服务（Ollama / vLLM）被拦截？**
   网关默认拦截回环与私有网段防 SSRF。如需转发至内网推理节点，请显式开启 `PILOT_ALLOW_PRIVATE_UPSTREAM=true`（云元数据地址 `169.254.169.254` 仍永久封死）。
3. **国内/内网机器需通过代理访问海外官方 API，同时直连国内厂商（如 DeepSeek）？**
   在进程启动环境变量中设置 `PILOT_OUTBOUND_PROXY=http://127.0.0.1:7890`（或 `socks5h://127.0.0.1:1080`），然后在控制台编辑国内渠道关闭「遵循系统出站代理」开关即可实现海外走代理、国内直连分流（为防后台 SSRF，代理地址仅限启动参数/环境变量配置）。
4. **健康检查与平滑重启**：
   探针地址为 `GET /healthz`（正常返回 `200 OK`；收到 `SIGTERM` 排空在途流期间立即返回 `503 Service Unavailable`，最多等待 `10s` 完成在途流断流落账后再关闭数据库连接）。
5. **SQLite 在线备份**：
   数据库运行于 `WAL` 模式，切勿在写入期间仅复制单个 `.db` 文件而遗漏 `-wal` 日志。推荐使用在线快照命令：
   ```bash
   sqlite3 /var/lib/pilot-gate/pilot-gate.db "VACUUM INTO '/backup/pilot-gate-$(date +%F).db';"
   ```

---

## 快速上手：3 步跑通第一条请求

### 第 1 步：管理员登录控制台配置上游与定价
浏览器访问 `https://llm.example.com/console/`（或本地 `http://localhost:8080/console/`）使用管理员账号登录：
1. **上游渠道与号池**：点击「新建上游渠道」选择接口协议并填入对应 Base URL：
   - **OpenAI 兼容渠道**：填写带 `/v1` 的地址，如 `https://api.openai.com/v1` 或 `https://api.deepseek.com/v1`；
   - **Anthropic 原生渠道**：填写 `https://api.anthropic.com`（若使用已带 `/v1` 的第三方中转也可直接填入，网关会自动防重复拼接 `/v1`）；
   - 填入一把或多把上游 API Key 并保存后，可在右侧抽屉点击「**测试连通性**」一键校验连通状态并复制上游模型 ID。
2. **模型定价目录**：添加对外开放的逻辑模型 ID（如 `gpt-6.2-astra`、`gpt-6.2-sol`、`claude-opus-5-5`、`claude-sonnet-5-5`、`deepseek-v4-pro`、`text-embedding-3-small`）及每百万 Token 输入 / 可选缓存命中输入 / 输出美元单价。
3. **租户与券码治理**：按需签发一次性注册**邀请码**与充值**兑换码**（未核销券码可随时作废），或直接为账户调额、重置口令。

### 第 2 步：核销额度并签发虚拟子 Key
在控制台「总览与钱包」输入兑换码充值（或管理员直接调额）后，进入「**我的 API Keys**」点击新建，复制仅展示一次的 `sk-pilot-...` 子 Key（也可直接在左侧「流式调试台」选 Key 在线验证）。

### 第 3 步：接入 Claude Code、Codex CLI 或官方 SDK

#### 数据面原生接口速查

| 协议体系 | 端点 | 客户端 Base URL 规范 | 鉴权头（二选一） | 说明 |
|---|---|---|---|---|
| **Anthropic / Claude** | `POST /v1/messages` | `https://llm.example.com`（**不含 `/v1`**） | `x-api-key` 或 `Authorization: Bearer` | 原生消息流式/非流式，支持 Prompt Caching 拆分计费 |
| **Anthropic / Claude** | `POST /v1/messages/count_tokens` | `https://llm.example.com`（**不含 `/v1`**） | `x-api-key` 或 `Authorization: Bearer` | Token 计数免费不扣费，上游 404/501 时自动估算兜底 |
| **OpenAI 兼容** | `POST /v1/chat/completions` | `https://llm.example.com/v1`（**含 `/v1`**） | `Authorization: Bearer` 或 `x-api-key` | 兼容标准对话与推理流，支持缓存命中折扣计费 |
| **OpenAI Responses** | `POST /v1/responses` | `https://llm.example.com/v1`（**含 `/v1`**） | `Authorization: Bearer` 或 `x-api-key` | 原生适配 Codex CLI / Responses API，不注入非标 `stream_options` |
| **OpenAI Embeddings** | `POST /v1/embeddings` | `https://llm.example.com/v1`（**含 `/v1`**） | `Authorization: Bearer` 或 `x-api-key` | 文本向量化按输入 Token 精确结算 |
| **通用模型清单** | `GET /v1/models` | `https://llm.example.com/v1` | `Authorization: Bearer` 或 `x-api-key` | 按子 Key 白名单与健康渠道聚合返回可用模型 |

**Claude Code 原生接入（`POST /v1/messages` + `count_tokens` + Prompt Caching）**

```bash
# 注意：ANTHROPIC_BASE_URL 填写网关根域名，末尾不要加 /v1（SDK 会自动拼接 /v1/messages）
export ANTHROPIC_BASE_URL="https://llm.example.com"
export ANTHROPIC_AUTH_TOKEN="sk-pilot-your-subkey"
claude
```

**cURL Claude 原生消息接口（`POST /v1/messages`）**

```bash
curl https://llm.example.com/v1/messages \
  -H "x-api-key: sk-pilot-your-subkey" \
  -H "anthropic-version: 2023-06-01" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "claude-opus-5-5",
    "max_tokens": 1024,
    "stream": true,
    "messages": [{"role": "user", "content": "用一句话介绍 Rust 所有权机制"}]
  }'
```

**Python 官方 `anthropic` SDK 零改代码接入**

```python
from anthropic import Anthropic

client = Anthropic(
    base_url="https://llm.example.com",  # 不含 /v1
    api_key="sk-pilot-your-subkey",
)

message = client.messages.create(
    model="claude-opus-5-5",
    max_tokens=1024,
    messages=[{"role": "user", "content": "Hello!"}],
)
print(message.content[0].text)
```

**Codex CLI / OpenAI Responses API 接入（`POST /v1/responses`）**

在 `~/.codex/config.toml`（或 OpenAI SDK）中将 `base_url` 指向网关 `/v1`（网关原生转发 `/v1/responses` 且绝不注入非标 `stream_options`）：

```toml
model = "gpt-6.2-astra"
model_provider = "pilot"

[model_providers.pilot]
name = "Pilot Gate"
base_url = "https://llm.example.com/v1"
env_key = "OPENAI_API_KEY"
wire_api = "responses"
```

**cURL 流式对话（`POST /v1/chat/completions`）**

```bash
curl https://llm.example.com/v1/chat/completions \
  -H "Authorization: Bearer sk-pilot-your-subkey" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "gpt-6.2-sol",
    "stream": true,
    "messages": [{"role": "user", "content": "用一句话介绍 Rust 所有权机制"}]
  }'
```

**cURL 文本向量化（`POST /v1/embeddings`）**

```bash
curl https://llm.example.com/v1/embeddings \
  -H "Authorization: Bearer sk-pilot-your-subkey" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "text-embedding-3-small",
    "input": "Pilot Gate single-binary LLM gateway"
  }'
```

**Python 官方 `openai` SDK 零改代码接入**

```python
from openai import OpenAI

client = OpenAI(
    base_url="https://llm.example.com/v1",
    api_key="sk-pilot-your-subkey",
)

resp = client.chat.completions.create(
    model="gpt-6.2-sol",
    messages=[{"role": "user", "content": "Hello!"}],
)
print(resp.choices[0].message.content)
```

---

## 配置参数速查表

所有参数均同时支持环境变量与同名 CLI 选项（`--dev` 本地演示模式除外，生产环境严禁传 `--dev`）：

### 核心安全与基础监听

| 环境变量 | CLI 参数 | 默认值 | 说明 |
|---|---|---|---|
| `PILOT_MASTER_KEY` | `--master-key` | *生产必填* | 至少 32 字节随机密钥（Base64 / Hex），用于加密落库的上游 API Key |
| `PILOT_ADMIN_EMAIL` | `--admin-email` | *首启建库必填* | 首次初始化创建的管理员邮箱（库内已有管理员后可省略） |
| `PILOT_ADMIN_PASSWORD` | `--admin-password` | *首启建库必填* | 初始管理员口令（生产态至少 8 位且拦截常见弱口令） |
| `PILOT_BIND_ADDR` | `--bind-addr` | `127.0.0.1:8080` | HTTP 监听地址（Docker 容器内默认为 `0.0.0.0:8080`） |
| `PILOT_DATABASE_URL` | `--database-url` | `sqlite://pilot-gate.db?mode=rwc` | SQLite 数据库文件路径连接串 |
| `PILOT_ADMIN_PATH` | `--admin-path` | `/console` | 管控台挂载子路径（匹配 `/[a-zA-Z0-9_-]+`，禁 `/v1`、`/healthz`） |
| `PILOT_SITE_NAME` | `--site-name` | `Pilot Gate` | 自定义控制台品牌显示名称与浏览器标题（最长 64 字符，自动 HTML 转义） |
| `PILOT_TURNSTILE_SITE_KEY` | `--turnstile-site-key` | 空（关闭） | Cloudflare Turnstile Site Key（需与 `PILOT_TURNSTILE_SECRET_KEY` 成对配置，开启登录与注册人机验证） |
| `PILOT_TURNSTILE_SECRET_KEY` | `--turnstile-secret-key` | 空（关闭） | Cloudflare Turnstile Secret Key（成对校验，上游故障时 Fail-closed 拒绝放行） |
| `PILOT_COOKIE_SECURE` | `--cookie-secure` | 生产 `true` / `--dev` `false` | 会话 Cookie 是否带 `Secure` 标志 |

### 网络边界、并发水位与运维治理

| 环境变量 | CLI 参数 | 默认值 | 说明 |
|---|---|---|---|
| `PILOT_TRUSTED_PROXIES` | `--trusted-proxies` | 空（忽略转发头） | 逗号分隔的可信反代 IP/CIDR 白名单，右起剥离可信跳点提取真实客户端 IP |
| `PILOT_ALLOW_PRIVATE_UPSTREAM` | `--allow-private-upstream` | `false` | 是否允许转发至私网/回环上游（如内网 Ollama/vLLM；`169.254.169.254` 始终封禁） |
| `PILOT_OUTBOUND_PROXY` | `--outbound-proxy` | 空（全部直连） | 可选全局出站代理（支持 `http://`、`https://`、`socks5://`、`socks5h://`，如 `http://127.0.0.1:7890`）；渠道可在控制台单独关闭「遵循系统出站代理」直连分流 |
| `PILOT_MAX_USER_INFLIGHT` | `--max-user-inflight` | `16` | 单租户最大并发在途请求数（`1..=1024`） |
| `PILOT_INFLIGHT_RESERVE_NANO_USD` | `--inflight-reserve-nano-usd` | `10000000`（`$0.01`） | 多并发在途流每路软水位预留额（`0..=1_000_000_000_000` nano-USD） |
| `PILOT_LOG_RETENTION_DAYS` | `--log-retention-days` | `30` | `usage_logs` 保留天数（`0..=3650`，`0` 永久保留；`wallet_ledger` 永不清理） |
| `PILOT_DIST_DIR` | `--dist-dir` | 空（用内嵌资源） | 可选覆盖静态前端目录路径 |
| `PILOT_LOG_FORMAT` | — | `compact` | 设为 `json` 输出结构化 JSON 日志（配合 `RUST_LOG` 控制日志级别） |

---

## 从源码构建与本地开发

### 1. 编译生产单文件二进制

前置环境：**Node.js 22+** 与 **Rust 1.94+**（仓库 `rust-toolchain.toml` 固定 CI/容器工具链为 `1.100.0`）。

```bash
npm --prefix web ci
npm --prefix web run build
cargo build --release --locked --bin pilot-gate --features embed-assets
# 产物路径：target/release/pilot-gate（Windows 为 pilot-gate.exe）
```

### 2. 本地 `--dev` 演示模式与前端热更新

无需配置任何密钥或真实上游，加 `--dev` 即可自动播种演示账号、邀请码、兑换码与进程内 `mock://` 确定性流式仿真上游：

```bash
# 全栈内嵌演示模式（访问 http://127.0.0.1:8080/console/）
npm --prefix web ci && npm --prefix web run build
cargo run --bin pilot-gate --features embed-assets -- --dev
```

- 演示管理员：`admin@pilot.local` / `pilot-admin-dev`
- 演示普通租户：`demo@pilot.local` / `pilot-user-dev`
- 默认预置模型目录：`gpt-6.2-sol`、`gpt-6.2-astra`、`claude-opus-5-5`、`claude-sonnet-5-5`、`claude-haiku-5-5`、`deepseek-v4-pro`、`deepseek-v4-flash`、`text-embedding-3-small`

若单独调整前端界面，可直接启动内置有状态 Mock API 的 Vite 开发服务器（无需启动 Rust 后端）：

```bash
npm --prefix web run dev
# 访问 http://localhost:5173/console/
# 视觉陈列页：http://localhost:5173/console/__showcase
# 6 类状态快速预览：任意路由追加 ?__mock=empty | filtered-empty | dense | degraded | offline | session-expired
```

### 3. 一键全栈质量门禁与工程文档

```bash
# Linux / macOS / Git Bash 10 步全栈门禁
bash scripts/verify.sh

# Windows PowerShell 10 步全栈门禁
powershell -ExecutionPolicy Bypass -File scripts/verify.ps1

# Playwright 双主题 × 宽窄双视口 + Axe 无障碍 E2E 终验
npm --prefix web exec playwright test
```

- 系统架构、模块边界与核心 ADR：[ARCHITECTURE.md](./ARCHITECTURE.md)
- 维护者与智能体工程红线：[AGENTS.md](./AGENTS.md)

---

## 开源许可（License）

本项目基于 [MIT License](./LICENSE) 开源。
