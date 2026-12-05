# Pilot Gate

单二进制、零外部依赖的轻量化多协议 LLM 网关与多租户虚拟子 Key（`sk-pilot-...`）自服务平台。

内置前端控制台（默认 `/console`）与 SQLite 数据库，无需部署 Redis、PostgreSQL 或 Node.js，开箱支持 **OpenAI** 与 **Anthropic / Claude** 原生协议。

## 核心特性

- **双协议原生转发**：支持 OpenAI（`/v1/chat/completions`、`/v1/responses`、`/v1/embeddings`、`/v1/models`）与 Anthropic（`/v1/messages`、`/v1/messages/count_tokens`），兼容 `Authorization: Bearer` 与 `x-api-key`。
- **多渠道高可用**：按协议隔离渠道，支持优先级、权重、多 Key 号池轮转与首包前自动故障切换，可选全局出站代理并按渠道直连分流。
- **多租户与子 Key 管控**：支持邀请码开户、兑换码充值、子 Key 额度/RPM/模型白名单/有效期控制，以及在线流式调试台。
- **安全与隐私**：上游 Key 经 `AES-256-GCM` 加密存储，不记录用户 Prompt 与回复正文；可选 Cloudflare Turnstile 人机验证与自定义站点名称。

## 快速部署

### Docker Compose（推荐）

```bash
cp .env.example .env
# 编辑 .env：填入 openssl rand -base64 32 生成的 PILOT_MASTER_KEY 与初始管理员账号密码
docker compose up -d --build
```

启动后访问 `http://127.0.0.1:8080/console/`，健康检查接口为 `GET /healthz`。

### 单二进制运行

```bash
export PILOT_MASTER_KEY="$(openssl rand -base64 32)"
export PILOT_ADMIN_EMAIL="admin@example.com"
export PILOT_ADMIN_PASSWORD="ReplaceWithStrongPassword#2026"
./pilot-gate
```

> 生产环境建议套 Caddy / Nginx 提供 HTTPS，并关闭反代缓冲（Nginx 设 `proxy_buffering off;`、Caddy 设 `flush_interval -1`），反代场景同步配置 `PILOT_TRUSTED_PROXIES`。

## 客户端接入

先在控制台配置上游渠道与模型定价，创建 `sk-pilot-...` 子 Key 后即可接入：

| 协议 | Base URL | 常用端点 |
|---|---|---|
| **Anthropic / Claude** | `https://your-domain.com`（不含 `/v1`） | `POST /v1/messages`、`POST /v1/messages/count_tokens` |
| **OpenAI / Codex** | `https://your-domain.com/v1`（含 `/v1`） | `POST /v1/chat/completions`、`POST /v1/responses`、`POST /v1/embeddings`、`GET /v1/models` |

**Claude Code**

```bash
export ANTHROPIC_BASE_URL="https://your-domain.com"
export ANTHROPIC_AUTH_TOKEN="sk-pilot-your-subkey"
claude
```

**Python（OpenAI / Anthropic SDK）**

```python
# OpenAI
from openai import OpenAI
client = OpenAI(base_url="https://your-domain.com/v1", api_key="sk-pilot-your-subkey")

# Anthropic
from anthropic import Anthropic
client = Anthropic(base_url="https://your-domain.com", api_key="sk-pilot-your-subkey")
```

## 常用配置

所有项均支持环境变量与同名 CLI 参数，完整清单与默认值见 [.env.example](./.env.example)：

| 环境变量 | 默认值 | 说明 |
|---|---|---|
| `PILOT_MASTER_KEY` | *必填* | 至少 32 字节随机密钥，用于加密上游 API Key（切勿修改） |
| `PILOT_ADMIN_EMAIL` / `PILOT_ADMIN_PASSWORD` | *首启必填* | 首次建库引导管理员凭证，初始化后可移除 |
| `PILOT_BIND_ADDR` | `127.0.0.1:8080` | HTTP 监听地址（容器内默认 `0.0.0.0:8080`） |
| `PILOT_DATABASE_URL` | `sqlite://pilot-gate.db?mode=rwc` | SQLite 数据库连接串 |
| `PILOT_ADMIN_PATH` | `/console` | 控制台挂载路径 |
| `PILOT_SITE_NAME` | `Pilot Gate` | 自定义站点品牌名与页面标题 |
| `PILOT_TURNSTILE_SITE_KEY` / `PILOT_TURNSTILE_SECRET_KEY` | 空（关闭） | Cloudflare Turnstile 登录/注册验证（需成对配置） |
| `PILOT_OUTBOUND_PROXY` | 空（直连） | 可选出站代理（`http/https/socks5/socks5h`） |
| `PILOT_TRUSTED_PROXIES` | 空 | 可信反代 CIDR（如 `127.0.0.1/8,::1`） |
| `PILOT_COOKIE_SECURE` | `true` | 纯 HTTP 内网调试时设为 `false` |
| `PILOT_ALLOW_PRIVATE_UPSTREAM` | `false` | 转发至本机/内网推理服务（如 Ollama / vLLM）时设为 `true` |

## 源码构建与本地开发

前置环境：Node.js 22+、Rust 1.94+。

```bash
# 编译生产单文件二进制（产物位于 target/release/pilot-gate）
npm --prefix web ci && npm --prefix web run build
cargo build --release --locked --bin pilot-gate --features embed-assets

# 本地演示模式（内置演示账号与模拟上游，访问 http://127.0.0.1:8080/console/）
# 管理员: admin@pilot.local / pilot-admin-dev | 租户: demo@pilot.local / pilot-user-dev
cargo run --bin pilot-gate --features embed-assets -- --dev
```

- 架构与模块说明：[ARCHITECTURE.md](./ARCHITECTURE.md)
- 验证脚本：`bash scripts/verify.sh`（Linux/macOS）或 `powershell -ExecutionPolicy Bypass -File scripts/verify.ps1`（Windows）

## License

[MIT](./LICENSE)
