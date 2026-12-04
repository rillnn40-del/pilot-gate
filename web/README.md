# Pilot Gate Web Console (`web/`)

Pilot Gate 内嵌管控台前端工程，基于 **React 19 + TypeScript (strict) + Vite 8 (Rolldown) + Tailwind CSS v4 + Radix Primitives** 构建，采用「落日暖纸像素风」（暖纸浅色 / 暖黑深色双主题，74 组 WCAG AA 对比度全绿）。

## 单包内嵌与严格 CSP 契约

- 生产构建通过 `vite.config.ts` 的 `rolldownOptions.output.codeSplitting: false` 强制输出**唯一 JS 与唯一 CSS** 静态包，适配 Rust 后端无 `'self'` 的严格每请求随机 `script-src 'nonce-{random}'` 响应头。
- 开发态有状态 Mock（`src/shared/mock/`）与视觉陈列页（`/__showcase`）仅在 `vite` 开发服务器下挂载，生产构建时经 Rolldown 100% Tree-shaking 剔除（生产包零字节残留）。

## 本地开发与有状态 Mock 预览

```bash
# 安装依赖
npm ci

# 启动前端开发服务器（内置完整有状态 Mock API 与 SSE 仿真，无需启动后端即可独立开发）
npm run dev
```

常用开发态路由与场景切换参数：
- **双主题 8 区视觉陈列页**：`http://localhost:5173/console/__showcase`
- **6 类界面态快速预览**：在任意控制台路由后追加 `?__mock=empty`、`?__mock=filtered-empty`、`?__mock=dense`、`?__mock=degraded`、`?__mock=offline` 或 `?__mock=session-expired`

## 验证与测试命令

```bash
# 1. 双主题 74 组 WCAG AA 对比度校验
python scripts/contrast.py src/styles/theme.css

# 2. TypeScript 严格类型检查与零警告 Lint
npm run typecheck
npm run lint

# 3. 纯函数与有状态 Mock 协议契约单测（Vitest）
npm run test -- --run

# 4. 单包生产构建
npm run build

# 5. 双主题 × 双视口（1440×900 / 390×844）× 6 态 + Axe 无障碍 E2E（Playwright）
npx playwright test
```
