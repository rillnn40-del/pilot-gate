import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import fs from "node:fs/promises";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "../..");
const DIST_ASSETS_DIR = path.resolve(__dirname, "../dist/assets");
const SLICE7_SCREENSHOT_DIR = path.resolve(__dirname, "../test-results/slice7");

function getBinaryPath(): string {
  const binName = process.platform === "win32" ? "pilot-gate.exe" : "pilot-gate";
  return path.join(REPO_ROOT, "target", "debug", binName);
}

function allocateFreePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      if (addr && typeof addr === "object") {
        const port = addr.port;
        srv.close((err) => (err ? reject(err) : resolve(port)));
      } else {
        srv.close(() => reject(new Error("Failed to resolve ephemeral port")));
      }
    });
    srv.on("error", reject);
  });
}

interface RawHttpResult {
  statusCode: number;
  headers: http.IncomingHttpHeaders;
  body: string;
}

/**
 * 使用 node:http 发送未经客户端 URL 规范化折叠的原始请求路径（确保 `..` 真实送达服务端路由层）。
 */
function sendRawHttpRequest(port: number, rawPath: string, method = "GET"): Promise<RawHttpResult> {
  return new Promise((resolve, reject) => {
    const req = http.request(
      {
        host: "127.0.0.1",
        port,
        method,
        path: rawPath,
        headers: {
          Host: `127.0.0.1:${port}`,
        },
      },
      (res) => {
        const chunks: Buffer[] = [];
        res.on("data", (chunk: Buffer | string) => {
          chunks.push(typeof chunk === "string" ? Buffer.from(chunk) : chunk);
        });
        res.on("end", () => {
          resolve({
            statusCode: res.statusCode ?? 0,
            headers: res.headers,
            body: Buffer.concat(chunks).toString("utf-8"),
          });
        });
      },
    );
    req.on("error", reject);
    req.end();
  });
}

async function waitForHealthz(port: number, timeoutMs = 15_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await sendRawHttpRequest(port, "/healthz");
      if (res.statusCode === 200) {
        return;
      }
    } catch {
      /* server still starting */
    }
    await new Promise((r) => setTimeout(r, 120));
  }
  throw new Error(`pilot-gate binary did not become healthy on port ${port} within ${timeoutMs}ms`);
}

test.describe("Slice 7 Real Embedded Binary — 真实 Rust pilot-gate 单包内嵌严格 Nonce CSP、/console 双斜杠与路径穿越 404 终验", () => {
  test.describe.configure({ mode: "serial", timeout: 90_000 });

  let serverProc: ChildProcess | null = null;
  let serverPort = 0;
  let tempDir = "";

  test.beforeAll(async () => {
    await fs.mkdir(SLICE7_SCREENSHOT_DIR, { recursive: true });

    // 核实构建产物满足单 JS + 单 CSS 硬不变量 #3
    const assetEntries = await fs.readdir(DIST_ASSETS_DIR);
    const jsBundles = assetEntries.filter((f) => f.endsWith(".js"));
    const cssBundles = assetEntries.filter((f) => f.endsWith(".css"));
    expect(jsBundles).toHaveLength(1);
    expect(cssBundles).toHaveLength(1);

    const binPath = getBinaryPath();
    execFileSync("cargo", ["build", "--bin", "pilot-gate", "--features", "embed-assets"], {
      cwd: REPO_ROOT,
      stdio: "inherit",
    });

    tempDir = await fs.mkdtemp(path.join(os.tmpdir(), "pilot-gate-slice7-"));
    const dbFile = path.join(tempDir, "real_e2e.db").replace(/\\/g, "/");
    serverPort = await allocateFreePort();

    // 不传 --dist-dir 且将 cwd 隔离至空临时目录，强制 100% 验证编译进 Rust 二进制内部的 rust-embed 静态产物！
    serverProc = spawn(
      binPath,
      [
        "--dev",
        "--bind-addr",
        `127.0.0.1:${serverPort}`,
        "--database-url",
        `sqlite://${dbFile}?mode=rwc`,
        "--admin-path",
        "/console",
      ],
      {
        cwd: tempDir,
        stdio: "ignore",
      },
    );

    await waitForHealthz(serverPort);
  });

  test.afterAll(async () => {
    if (serverProc && !serverProc.killed) {
      serverProc.kill();
      await new Promise((resolve) => {
        serverProc?.once("exit", resolve);
        setTimeout(resolve, 2_000);
      });
    }
    if (tempDir) {
      await fs.rm(tempDir, { recursive: true, force: true }).catch(() => undefined);
    }
  });

  test("HTTP 协议层：严格纯 script-src 'nonce-...'（零 'self'）、/console 与 /console/ 与 /console// 全量替换及原始路径穿越 404", async () => {
    const seenNonces = new Set<string>();
    let discoveredJsAsset = "";
    let discoveredCssAsset = "";

    for (const entryPath of ["/console", "/console/", "/console//", "/console/keys"]) {
      const res = await sendRawHttpRequest(serverPort, entryPath);
      expect(res.statusCode, `Expected 200 on ${entryPath}`).toBe(200);

      const csp = String(res.headers["content-security-policy"] ?? "");
      expect(csp).toContain("default-src 'self'");
      expect(csp).toContain("frame-ancestors 'none'");

      const scriptDirective = csp
        .split(";")
        .map((d) => d.trim())
        .find((d) => d.startsWith("script-src "));
      expect(scriptDirective).toBeDefined();
      expect(scriptDirective).not.toContain("'self'");
      expect(scriptDirective).not.toContain("'unsafe-inline'");
      expect(scriptDirective).not.toContain("'unsafe-eval'");

      const nonceMatch = /^script-src 'nonce-([A-Za-z0-9+/=]+)'$/.exec(scriptDirective ?? "");
      expect(nonceMatch).not.toBeNull();
      const nonce = nonceMatch?.[1] ?? "";
      expect(Buffer.from(nonce, "base64").length).toBe(16);
      seenNonces.add(nonce);

      // 安全响应头完整性
      expect(res.headers["cache-control"]).toBe("no-store");
      expect(res.headers["x-frame-options"]).toBe("DENY");
      expect(res.headers["x-content-type-options"]).toBe("nosniff");
      expect(res.headers["referrer-policy"]).toBe("no-referrer");
      expect(res.headers["x-robots-tag"]).toBe("noindex, nofollow");

      // 页面源码零残留占位符，且所有 script / stylesheet 标签携带与响应头完全一致的随机 Nonce
      expect(res.body).not.toContain("__CSP_NONCE__");
      expect(res.body).not.toContain("__ADMIN_PATH__");
      expect(res.body).not.toContain('"./assets/');
      expect(res.body).toContain('<meta name="app-admin-base" content="/console" />');

      const nonceAttrCount = res.body.split(`nonce="${nonce}"`).length - 1;
      expect(nonceAttrCount).toBeGreaterThanOrEqual(2);

      const jsMatch = /src="(\/console\/assets\/[^"]+\.js)"/.exec(res.body);
      const cssMatch = /href="(\/console\/assets\/[^"]+\.css)"/.exec(res.body);
      expect(jsMatch).not.toBeNull();
      expect(cssMatch).not.toBeNull();
      discoveredJsAsset = jsMatch?.[1] ?? "";
      discoveredCssAsset = cssMatch?.[1] ?? "";
    }

    // 4 次请求必须生成 4 个互不相同的一次性随机 Nonce
    expect(seenNonces.size).toBe(4);

    // 静态哈希资源返回 200 + immutable + nosniff
    for (const assetPath of [discoveredJsAsset, discoveredCssAsset]) {
      const assetRes = await sendRawHttpRequest(serverPort, assetPath);
      expect(assetRes.statusCode).toBe(200);
      expect(assetRes.headers["cache-control"]).toBe("public, max-age=31536000, immutable");
      expect(assetRes.headers["x-content-type-options"]).toBe("nosniff");
    }

    // 原始未折叠路径穿越探测（字面量 `..`、URL 编码 `%2e%2e`、反斜杠 `%5c`）一律严格返回 404
    for (const maliciousPath of [
      "/console/assets/../../config.json",
      "/console/assets/../../Cargo.toml",
      "/console/assets/..%2f..%2fCargo.toml",
      "/console/assets/%2e%2e/index.html",
      "/console/assets/%2e%2e%5cCargo.toml",
    ]) {
      const travRes = await sendRawHttpRequest(serverPort, maliciousPath);
      expect(travRes.statusCode, `Expected 404 for ${maliciousPath}`).toBe(404);
    }

    // 精确根路径 GET / 动态 307 临时重定向至 /console/，未知顶层路径 /outside-route 保持 404
    const rootRes = await sendRawHttpRequest(serverPort, "/");
    expect(rootRes.statusCode).toBe(307);
    expect(rootRes.headers.location).toBe("/console/");
    expect(rootRes.headers["cache-control"]).toBe("no-store");
    expect(rootRes.headers["x-content-type-options"]).toBe("nosniff");

    const outsideRes = await sendRawHttpRequest(serverPort, "/outside-route");
    expect(outsideRes.statusCode).toBe(404);

    // 未知 API（含双斜杠 `/console//api/unknown`）返回结构化 404 NOT_FOUND JSON，且 x-request-id 与 error.requestId 逐字节同源对齐
    for (const unknownApi of ["/console/api/does-not-exist", "/console//api/does-not-exist"]) {
      const apiRes = await sendRawHttpRequest(serverPort, unknownApi);
      expect(apiRes.statusCode).toBe(404);
      expect(String(apiRes.headers["content-type"] ?? "")).toContain("application/json");
      const headerReqId = String(apiRes.headers["x-request-id"] ?? "");
      expect(headerReqId).toMatch(/^req_[0-9a-f]+$/);
      const parsed = JSON.parse(apiRes.body) as { error: { code: string; requestId: string } };
      expect(parsed.error.code).toBe("NOT_FOUND");
      expect(parsed.error.requestId).toBe(headerReqId);
    }
  });

  test("自定义 --admin-path /panel：GET / 动态 307 临时引导至 /panel/ 且 /outside-route 仍返回 404", async () => {
    const panelPort = await allocateFreePort();
    const panelDbFile = path.join(tempDir, "real_e2e_panel.db").replace(/\\/g, "/");
    const panelProc = spawn(
      getBinaryPath(),
      [
        "--dev",
        "--bind-addr",
        `127.0.0.1:${panelPort}`,
        "--database-url",
        `sqlite://${panelDbFile}?mode=rwc`,
        "--admin-path",
        "/panel",
      ],
      {
        cwd: tempDir,
        stdio: "ignore",
      },
    );

    try {
      await waitForHealthz(panelPort);

      const rootRes = await sendRawHttpRequest(panelPort, "/");
      expect(rootRes.statusCode).toBe(307);
      expect(rootRes.headers.location).toBe("/panel/");
      expect(rootRes.headers["cache-control"]).toBe("no-store");
      expect(rootRes.headers["x-content-type-options"]).toBe("nosniff");

      const panelHtmlRes = await sendRawHttpRequest(panelPort, "/panel/");
      expect(panelHtmlRes.statusCode).toBe(200);
      expect(panelHtmlRes.body).toContain('<meta name="app-admin-base" content="/panel" />');

      const outsideRes = await sendRawHttpRequest(panelPort, "/outside-route");
      expect(outsideRes.statusCode).toBe(404);
    } finally {
      if (!panelProc.killed) {
        panelProc.kill();
        await new Promise((resolve) => {
          panelProc.once("exit", resolve);
          setTimeout(resolve, 2_000);
        });
      }
    }
  });

  test("真机 Chromium 全链路：浅/深双主题下访问 /console、/console/、/console//，真实登录并跑通全视图、流式结算、SSE 监控与零 CSP 报错", async ({
    browser,
  }) => {
    const baseOrigin = `http://127.0.0.1:${serverPort}`;

    for (const scheme of ["light", "dark"] as const) {
      const ctx = await browser.newContext({
        colorScheme: scheme,
        viewport: { width: 1440, height: 900 },
        reducedMotion: "reduce",
      });

      try {
        const page = await ctx.newPage();
        const consoleErrors: string[] = [];
        const externalRequests: string[] = [];

        page.on("console", (msg) => {
          if (msg.type() === "error") {
            const text = msg.text();
            // 仅放行首次未登录探测 /api/bootstrap 的预期 401 网络层日志；任何 `Refused to` CSP 报错一律失败！
            if (text.includes("Refused to") || !text.includes("status of 401")) {
              consoleErrors.push(text);
            }
          }
        });
        page.on("pageerror", (err) => consoleErrors.push(err.message));
        page.on("request", (req) => {
          const url = req.url();
          if (!url.startsWith(baseOrigin) && !url.startsWith("data:") && !url.startsWith("blob:")) {
            externalRequests.push(url);
          }
        });

        // 1. 依次验证 `/console`（无尾斜杠）、`/console/`（单斜杠）、`/console//`（双斜杠）真机渲染零报错！
        for (const suffix of ["/console", "/console/", "/console//"]) {
          await page.goto(`${baseOrigin}${suffix}`, { waitUntil: "domcontentloaded" });
          await expect(page.getByRole("heading", { name: "登录控制台" })).toBeVisible();
        }

        // 2. 在真实严格 Nonce CSP 响应头下登录内置开发管理员账号 (`admin@pilot.local` / `pilot-admin-dev`)
        await page.getByLabel("邮箱地址").fill("admin@pilot.local");
        await page.getByLabel("登录密码").fill("pilot-admin-dev");
        await page.getByRole("button", { name: "登录进入工作台" }).click();

        await expect(page.getByRole("heading", { name: "总览与钱包", level: 1 })).toBeVisible();
        await expect(page.getByRole("heading", { name: "当前账户实时可用余额" })).toBeVisible();

        const overviewAxe = await new AxeBuilder({ page })
          .withTags(["wcag2a", "wcag2aa"])
          .analyze();
        expect(overviewAxe.violations).toEqual([]);

        if (scheme === "light") {
          // 3. 在真实 SQLite + Argon2 + AES-GCM + mock:// 后端上跑通子 Key 签发 -> Playground 流式结算 -> 日志核验 -> 实时监控 SSE
          const nav = page.getByRole("navigation", { name: "控制台主导航" });

          // (a) /keys 真实创建一把子 Key
          await nav.getByRole("link", { name: /我的 API Keys/ }).click();
          await expect(page.getByRole("heading", { name: "我的 API Keys", level: 1 })).toBeVisible();
          await page.getByRole("button", { name: "创建子 Key" }).click();
          const createDialog = page.getByRole("dialog", { name: "创建虚拟子 Key" });
          await createDialog.getByLabel("子密钥备注名称").fill("Real Rust Binary Key");
          await createDialog.getByRole("button", { name: "立即签发子 Key" }).click();

          const issuedDialog = page.getByRole("dialog", { name: "虚拟子 Key 已生成" });
          await expect(issuedDialog).toBeVisible();
          const rawKey = await issuedDialog.getByLabel("完整虚拟子密钥明文").inputValue();
          expect(rawKey).toMatch(/^sk-pilot-[0-9a-f]+$/);
          await issuedDialog.getByRole("button", { name: "我已妥善保存，关闭" }).click();
          await expect(issuedDialog).toBeHidden();

          // (b) /playground 真实流式调用网关 + 原子扣费
          await nav.getByRole("link", { name: /流式调试台/ }).click();
          await expect(page.getByRole("heading", { name: "流式调试台", level: 1 })).toBeVisible();
          const secretSentinel = `REAL_RUST_ZERO_LOG_PROMPT_${Date.now()}`;
          await page.getByRole("textbox", { name: /User 提示词/ }).fill(secretSentinel);
          await page.getByRole("button", { name: /发送请求/ }).click();

          await expect(page.getByTestId("playground-output-box")).toContainText("Pilot Gate", {
            timeout: 10_000,
          });
          await expect(page.getByTestId("playground-meta-capsules")).toBeVisible();

          // (c) /logs 验证真实 SQLite 键集游标日志到达且零 Prompt 泄露 + 打开详情抽屉
          await nav.getByRole("link", { name: /调用明细日志/ }).click();
          await expect(page.getByRole("heading", { name: "调用明细日志", level: 1 })).toBeVisible();
          const firstRow = page.locator("tbody tr").first();
          await expect(firstRow).toBeVisible();
          const logsText = await page.locator("body").innerText();
          expect(logsText).not.toContain(secretSentinel);

          await firstRow.click();
          const logSheet = page.getByTestId("log-detail-sheet");
          await expect(logSheet).toBeVisible();
          await page.keyboard.press("Escape");
          await expect(logSheet).toBeHidden();

          // (d) 点遍管理端全视图（/admin/channels、/admin/pricing、/admin/tenants、/admin/live 实时 SSE）+ 命令面板
          await nav.getByRole("link", { name: /上游渠道与号池/ }).click();
          await expect(page.getByRole("heading", { name: "上游渠道与号池", level: 1 })).toBeVisible();
          await expect(page.getByText("Local Mock Upstream")).toBeVisible();

          await nav.getByRole("link", { name: /模型定价目录/ }).click();
          await expect(page.getByRole("heading", { name: "模型定价目录", level: 1 })).toBeVisible();

          await nav.getByRole("link", { name: /租户与券码治理/ }).click();
          await expect(page.getByRole("heading", { name: "租户与券码治理", level: 1 })).toBeVisible();

          await nav.getByRole("link", { name: /实时流量监控/ }).click();
          await expect(page.getByRole("heading", { name: "实时流量监控", level: 1 })).toBeVisible();
          await expect(page.getByTestId("live-connection-badge")).toContainText("实时流在线");

          await page.keyboard.press("Control+k");
          await expect(page.getByRole("dialog", { name: "控制台命令面板" })).toBeVisible();
          await page.keyboard.press("Escape");
        }

        await page.screenshot({
          path: path.join(SLICE7_SCREENSHOT_DIR, `real-rust-binary-${scheme}.png`),
        });

        const finalAxe = await new AxeBuilder({ page })
          .withTags(["wcag2a", "wcag2aa"])
          .analyze();
        expect(finalAxe.violations).toEqual([]);

        expect(consoleErrors).toEqual([]);
        expect(externalRequests).toEqual([]);
      } finally {
        await ctx.close();
      }
    }
  });

  test("真机 Chromium 启用 Turnstile 与自定义 PILOT_SITE_NAME：条件 CSP 零放宽 'self'、动态脚本继承 Nonce 与 Axe 零违规", async ({
    browser,
  }) => {
    const turnstilePort = await allocateFreePort();
    const turnstileDbFile = path.join(tempDir, "real_e2e_turnstile.db").replace(/\\/g, "/");
    const customSiteName = "Yuara <Gate> & Co";
    const dummySiteKey = "1x00000000000000000000AA";
    const dummySecretKey = "1x0000000000000000000000000000000AA";

    const turnstileProc = spawn(
      getBinaryPath(),
      [
        "--dev",
        "--bind-addr",
        `127.0.0.1:${turnstilePort}`,
        "--database-url",
        `sqlite://${turnstileDbFile}?mode=rwc`,
        "--admin-path",
        "/console",
        "--site-name",
        customSiteName,
        "--turnstile-site-key",
        dummySiteKey,
        "--turnstile-secret-key",
        dummySecretKey,
      ],
      {
        cwd: tempDir,
        stdio: "ignore",
      },
    );

    try {
      await waitForHealthz(turnstilePort);

      // 1. HTTP 协议层：校验转义后的自定义站点名、Site Key、无残留占位符与条件 CSP 头
      const htmlRes = await sendRawHttpRequest(turnstilePort, "/console/");
      expect(htmlRes.statusCode).toBe(200);
      const csp = String(htmlRes.headers["content-security-policy"] ?? "");
      const scriptDirective = csp
        .split(";")
        .map((d) => d.trim())
        .find((d) => d.startsWith("script-src "));
      expect(scriptDirective).toMatch(
        /^script-src 'nonce-[A-Za-z0-9+/=]+' https:\/\/challenges\.cloudflare\.com$/,
      );
      expect(scriptDirective).not.toContain("'self'");
      expect(csp).toContain("frame-src https://challenges.cloudflare.com");
      expect(csp).toContain("connect-src 'self' https://challenges.cloudflare.com");

      expect(htmlRes.body).toContain("<title>Yuara &lt;Gate&gt; &amp; Co</title>");
      expect(htmlRes.body).toContain(
        '<meta name="app-site-name" content="Yuara &lt;Gate&gt; &amp; Co" />',
      );
      expect(htmlRes.body).toContain(
        `<meta name="app-turnstile-site-key" content="${dummySiteKey}" />`,
      );
      expect(htmlRes.body).not.toContain("__SITE_NAME__");
      expect(htmlRes.body).not.toContain("__TURNSTILE_SITE_KEY__");
      expect(htmlRes.body).not.toContain("__CSP_NONCE__");

      // 2. 真机 Chromium：在真实后端严格 CSP 下动态加载 api.js（不预置 window.turnstile），核验 Nonce 继承与零 CSP 拦截
      const ctx = await browser.newContext({
        colorScheme: "light",
        viewport: { width: 1440, height: 900 },
        reducedMotion: "reduce",
      });
      try {
        const page = await ctx.newPage();
        const consoleErrors: string[] = [];
        const pageErrors: string[] = [];
        page.on("console", (msg) => {
          if (msg.type() === "error") {
            const text = msg.text();
            if (text.includes("Refused to") || !text.includes("status of 401")) {
              consoleErrors.push(text);
            }
          }
        });
        page.on("pageerror", (err) => pageErrors.push(err.message));

        await page.route("https://challenges.cloudflare.com/turnstile/v0/api.js*", async (route) => {
          await route.fulfill({
            status: 200,
            contentType: "application/javascript",
            body: `
              window.turnstile = {
                render(el, opts) {
                  const btn = document.createElement("button");
                  btn.type = "button";
                  btn.dataset.testid = "real-csp-turnstile-btn";
                  btn.textContent = "verify:" + opts.sitekey + ":" + opts.action + ":" + opts.theme;
                  btn.addEventListener("click", () => opts.callback("XXXX.DUMMY.TOKEN.XXXX"));
                  el.appendChild(btn);
                  return "real-csp-widget-1";
                },
                reset() {},
                remove() {},
              };
            `,
          });
        });

        await page.goto(`http://127.0.0.1:${turnstilePort}/console/`, {
          waitUntil: "domcontentloaded",
        });

        await expect(page).toHaveTitle(customSiteName);
        await expect(page.getByText(customSiteName).first()).toBeVisible();
        await expect(page.getByTestId("real-csp-turnstile-btn")).toContainText(
          `verify:${dummySiteKey}:login:light`,
        );

        // 验证动态插入的 Turnstile <script> 成功继承了文档级 CSP Nonce
        const nonceCheck = await page.evaluate(() => {
          const allScripts = Array.from(document.querySelectorAll<HTMLScriptElement>("script"));
          const entry = allScripts.find((s) => s.type === "module");
          const turnstile = allScripts.find((s) =>
            s.src.startsWith("https://challenges.cloudflare.com/turnstile/v0/api.js"),
          );
          return {
            entryNonce: entry?.nonce ?? "",
            turnstileNonce: turnstile?.nonce ?? "",
          };
        });
        expect(nonceCheck.entryNonce.length).toBeGreaterThanOrEqual(16);
        expect(nonceCheck.turnstileNonce).toBe(nonceCheck.entryNonce);

        // 禁用态无障碍与 L2 零原生 title + Axe WCAG 2A/2AA 零违规
        const submitBtn = page.getByRole("button", { name: "登录进入工作台" });
        await expect(submitBtn).toBeDisabled();
        expect(await submitBtn.locator("..").getAttribute("title")).toBeNull();

        const authAxe = await new AxeBuilder({ page })
          .withTags(["wcag2a", "wcag2aa"])
          .analyze();
        expect(authAxe.violations).toEqual([]);

        // 完成验证 -> 启用按钮 -> 切深色主题自动复位禁用
        await page.getByTestId("real-csp-turnstile-btn").click();
        await expect(submitBtn).toBeEnabled();
        await page.getByRole("radio", { name: "暖黑深色主题" }).click();
        await expect(page.getByTestId("real-csp-turnstile-btn")).toContainText(
          `verify:${dummySiteKey}:login:dark`,
        );
        await expect(submitBtn).toBeDisabled();

        expect(consoleErrors).toEqual([]);
        expect(pageErrors).toEqual([]);
      } finally {
        await ctx.close();
      }
    } finally {
      if (!turnstileProc.killed) {
        turnstileProc.kill();
        await new Promise((resolve) => {
          turnstileProc.once("exit", resolve);
          setTimeout(resolve, 2_000);
        });
      }
    }
  });
});
