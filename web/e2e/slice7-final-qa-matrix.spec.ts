import fs from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import AxeBuilder from "@axe-core/playwright";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const SLICE7_SCREENSHOT_DIR = path.resolve(__dirname, "../test-results/slice7");

const VIEWPORTS = [
  { label: "desktop", width: 1440, height: 900 },
  { label: "mobile", width: 390, height: 844 },
] as const;

interface PageDiagnostics {
  consoleErrors: string[];
  externalRequests: string[];
}

function attachStrictDiagnostics(
  page: Page,
  options?: { allowExpectedStatuses?: number[] },
): PageDiagnostics {
  const consoleErrors: string[] = [];
  const externalRequests: string[] = [];
  const allowedStatuses = options?.allowExpectedStatuses ?? [];

  page.on("console", (msg) => {
    if (msg.type() === "error") {
      const text = msg.text();
      const isAllowedHttpNoise =
        !text.includes("Refused to") &&
        allowedStatuses.some((code) => text.includes(`status of ${code}`));
      if (!isAllowedHttpNoise) {
        consoleErrors.push(text);
      }
    }
  });

  page.on("pageerror", (err) => {
    consoleErrors.push(err.message);
  });

  page.on("request", (req) => {
    const url = req.url();
    if (
      !url.startsWith("http://127.0.0.1:") &&
      !url.startsWith("data:") &&
      !url.startsWith("blob:")
    ) {
      externalRequests.push(url);
    }
  });

  return { consoleErrors, externalRequests };
}

async function readEffectiveSurfaceBg(page: Page): Promise<string> {
  return page.evaluate(() => {
    for (const el of [document.body, document.documentElement]) {
      const bg = getComputedStyle(el).backgroundColor;
      if (bg && bg !== "rgba(0, 0, 0, 0)" && bg !== "transparent") {
        return bg;
      }
    }
    return "";
  });
}

async function assertNoHorizontalOverflow(page: Page, contextLabel: string): Promise<void> {
  const metrics = await page.evaluate(() => ({
    scrollWidth: document.documentElement.scrollWidth,
    innerWidth: window.innerWidth,
    bodyText: document.body.innerText,
  }));
  expect(
    metrics.scrollWidth,
    `Horizontal overflow detected in ${contextLabel}: scrollWidth=${metrics.scrollWidth} > innerWidth=${metrics.innerWidth}`,
  ).toBeLessThanOrEqual(metrics.innerWidth);
  expect(metrics.bodyText).not.toContain("NaN");
  expect(metrics.bodyText).not.toContain("undefined");
}

async function assertZeroAxeViolations(page: Page, contextLabel: string): Promise<void> {
  const results = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
  expect(results.violations, `Axe WCAG AA violations in ${contextLabel}`).toEqual([]);
}

async function setScenarioCookie(
  ctx: BrowserContext,
  scenario: "default" | "empty" | "filtered-empty" | "dense" | "degraded" | "offline" | "session-expired",
): Promise<void> {
  await ctx.addCookies([
    {
      name: "pilot_mock_scenario",
      value: scenario,
      domain: "127.0.0.1",
      path: "/console",
    },
  ]);
}

test.describe("Slice 7 Phase Final — 独立双主题 Context × 宽窄双视口 × 6 态 + 打开态浮层 Axe + 跨轮询零闪骨架门禁", () => {
  test.describe.configure({ mode: "serial", timeout: 90_000 });

  test.beforeAll(async () => {
    await fs.mkdir(SLICE7_SCREENSHOT_DIR, { recursive: true });
  });

  test("跨真实后台轮询零 [data-skeleton] 闪回、反系统主题硬刷新零闪白与打开态浮层（CommandPalette / Sheet / Dialog / AlertDialog / 窄屏抽屉）双主题 Axe 扫描", async ({
    browser,
    baseURL,
    request: _ensureWebServer,
  }) => {
    void _ensureWebServer;
    for (const scheme of ["light", "dark"] as const) {
      const ctx = await browser.newContext({
        baseURL: baseURL ?? "http://127.0.0.1:4173",
        colorScheme: scheme,
        viewport: { width: 1440, height: 900 },
        reducedMotion: "reduce",
      });

      try {
        const page = await ctx.newPage();
        const diag = attachStrictDiagnostics(page);

        await page.goto("/console/overview", { waitUntil: "domcontentloaded" });
        await expect(page.locator("main")).toBeVisible();
        await expect(page.getByRole("heading", { name: "当前账户实时可用余额" })).toBeVisible();

        // 1. 沿 [document.body, document.documentElement] 校验首帧主题底色与 color-scheme
        const surfaceBg = await readEffectiveSurfaceBg(page);
        expect(surfaceBg).toBe(scheme === "dark" ? "rgb(15, 13, 11)" : "rgb(250, 245, 236)");
        const colorSchemeProp = await page.evaluate(
          () => document.documentElement.style.colorScheme,
        );
        expect(colorSchemeProp).toBe(scheme);

        // 2. 开启 5s 自动刷新，先挂 MutationObserver 监听 [data-skeleton]，再跨至少一次真实 200 轮询响应
        await page.evaluate(() => {
          window.localStorage.setItem("pilot_poll_interval_sec", "5");
          window.dispatchEvent(new Event("pilot-poll-interval"));
          (window as unknown as { __skeletonFlashed: boolean }).__skeletonFlashed = false;
          new MutationObserver(() => {
            if (document.querySelector("[data-skeleton]")) {
              (window as unknown as { __skeletonFlashed: boolean }).__skeletonFlashed = true;
            }
          }).observe(document.body, { childList: true, subtree: true });
        });

        await page.waitForResponse(
          (res) => res.url().includes("/console/api/bootstrap") && res.status() === 200,
          { timeout: 12_000 },
        );
        const skeletonFlashed = await page.evaluate(
          () => (window as unknown as { __skeletonFlashed: boolean }).__skeletonFlashed,
        );
        expect(skeletonFlashed).toBe(false);

        await page.screenshot({
          path: path.join(SLICE7_SCREENSHOT_DIR, `overview-${scheme}-desktop.png`),
        });
        await assertZeroAxeViolations(page, `${scheme} desktop overview`);

        // 3. 打开顶部 14% 锚定命令面板 -> 校验 14% 锚定位置 + 打开态 Axe 扫描 + 截图
        await page.keyboard.press("Control+k");
        const cmdDialog = page.getByRole("dialog", { name: "控制台命令面板" });
        await expect(cmdDialog).toBeVisible();
        const cmdTopRatio = await cmdDialog.evaluate((el) => {
          const rect = el.getBoundingClientRect();
          return rect.top / window.innerHeight;
        });
        expect(cmdTopRatio).toBeGreaterThanOrEqual(0.11);
        expect(cmdTopRatio).toBeLessThanOrEqual(0.18);

        await assertZeroAxeViolations(page, `${scheme} open CommandPalette`);
        await page.screenshot({
          path: path.join(SLICE7_SCREENSHOT_DIR, `overlay-command-${scheme}.png`),
        });
        await page.keyboard.press("Escape");
        await expect(cmdDialog).toBeHidden();

        // 4. 导航至 /console/keys，依次扫描打开态 Dialog、右侧编辑 Sheet 与危险确认 AlertDialog
        await page.goto("/console/keys", { waitUntil: "domcontentloaded" });
        await expect(page.locator("main")).toBeVisible();
        await expect(
          page.getByRole("heading", { name: "虚拟子密钥生命周期工作台", level: 2 }),
        ).toBeVisible();

        // (a) 打开创建弹窗 Dialog -> Axe 扫描
        await page.getByRole("button", { name: "创建子 Key" }).click();
        const createDialog = page.getByRole("dialog", { name: "创建虚拟子 Key" });
        await expect(createDialog).toBeVisible();
        await assertZeroAxeViolations(page, `${scheme} open CreateKeyDialog`);
        await page.keyboard.press("Escape");
        await expect(createDialog).toBeHidden();

        // (b) 打开右侧详情编辑抽屉 Sheet -> Axe 扫描 + 截图
        const mainRow = page.locator("tr", { hasText: "主力研发网关 Key" });
        await mainRow.getByRole("button", { name: "编辑子密钥 主力研发网关 Key" }).click();
        const editSheet = page.getByRole("dialog", { name: "主力研发网关 Key" });
        await expect(editSheet).toBeVisible();
        await assertZeroAxeViolations(page, `${scheme} open EditKeySheet`);
        await page.screenshot({
          path: path.join(SLICE7_SCREENSHOT_DIR, `overlay-sheet-${scheme}.png`),
        });
        await page.keyboard.press("Escape");
        await expect(editSheet).toBeHidden();

        // (c) 打开危险确认框 AlertDialog -> Axe 扫描
        await mainRow.getByRole("button", { name: "吊销子密钥 主力研发网关 Key" }).click();
        const revokeAlert = page.getByRole("alertdialog", { name: "确认永久吊销虚拟子 Key？" });
        await expect(revokeAlert).toBeVisible();
        await assertZeroAxeViolations(page, `${scheme} open RevokeKeyAlertDialog`);
        await revokeAlert.getByRole("button", { name: "取消" }).click();
        await expect(revokeAlert).toBeHidden();

        // 5. 窄屏 390×844 打开左侧导航抽屉 Sheet -> Axe 扫描 + 截图
        await page.setViewportSize({ width: 390, height: 844 });
        await assertNoHorizontalOverflow(page, `${scheme} mobile /keys`);
        await assertZeroAxeViolations(page, `${scheme} mobile /keys`);

        await page.getByRole("button", { name: "打开导航菜单" }).click();
        const mobileDrawer = page.getByRole("dialog", { name: "控制台导航菜单" });
        await expect(mobileDrawer).toBeVisible();
        await assertZeroAxeViolations(page, `${scheme} open mobile navigation Sheet`);
        await page.screenshot({
          path: path.join(SLICE7_SCREENSHOT_DIR, `overlay-mobile-nav-${scheme}.png`),
        });
        await mobileDrawer.getByRole("button", { name: "关闭抽屉" }).click();
        await expect(mobileDrawer).toBeHidden();

        // 6. 中断点 768px 抽检（03_browser_qa_matrix.md 第 1 节）+ 强制切到与系统相反的主题后硬刷新验证首帧零闪白
        await page.setViewportSize({ width: 820, height: 900 });
        await assertNoHorizontalOverflow(page, `${scheme} tablet 820px /keys`);

        const oppositeTheme = scheme === "light" ? "dark" : "light";
        await page.evaluate((target) => {
          window.localStorage.setItem("app_theme", target);
        }, oppositeTheme);
        await page.reload({ waitUntil: "domcontentloaded" });
        await expect(page.locator("main")).toBeVisible();

        const reloadedBg = await readEffectiveSurfaceBg(page);
        expect(reloadedBg).toBe(
          oppositeTheme === "dark" ? "rgb(15, 13, 11)" : "rgb(250, 245, 236)",
        );
        const reloadedScheme = await page.evaluate(
          () => document.documentElement.style.colorScheme,
        );
        expect(reloadedScheme).toBe(oppositeTheme);

        expect(diag.consoleErrors).toEqual([]);
        expect(diag.externalRequests).toEqual([]);
      } finally {
        await ctx.close();
      }
    }
  });

  for (const scheme of ["light", "dark"] as const) {
    test(`[${scheme}] 独立 Context × 宽窄双视口 (1440×900 / 390×844) × 6 类界面态全矩阵截图与 Axe AA 审计`, async ({
      browser,
      baseURL,
      request,
    }) => {
      const ctx = await browser.newContext({
        baseURL: baseURL ?? "http://127.0.0.1:4173",
        colorScheme: scheme,
        viewport: { width: 1440, height: 900 },
        reducedMotion: "reduce",
      });

      try {
        const page = await ctx.newPage();
        const diag = attachStrictDiagnostics(page, { allowExpectedStatuses: [401, 503] });

        // --- 界面态 1：empty（首屏零数据空态） ---
        await setScenarioCookie(ctx, "empty");
        await page.goto("/console/keys", { waitUntil: "domcontentloaded" });
        await expect(page.getByTestId("keys-empty-state")).toBeVisible();
        for (const vp of VIEWPORTS) {
          await page.setViewportSize({ width: vp.width, height: vp.height });
          await assertNoHorizontalOverflow(page, `${scheme}-${vp.label}-empty`);
          await assertZeroAxeViolations(page, `${scheme}-${vp.label}-empty`);
          await page.screenshot({
            path: path.join(SLICE7_SCREENSHOT_DIR, `state-1-empty-${scheme}-${vp.label}.png`),
          });
        }

        // --- 界面态 2：filtered-empty（筛选无结果空态，与首屏空态视觉明确区分） ---
        await setScenarioCookie(ctx, "filtered-empty");
        await page.setViewportSize({ width: 1440, height: 900 });
        await page.goto("/console/logs?q=no_matching_trace_id", {
          waitUntil: "domcontentloaded",
        });
        await expect(page.getByTestId("logs-filtered-empty-state")).toBeVisible();
        for (const vp of VIEWPORTS) {
          await page.setViewportSize({ width: vp.width, height: vp.height });
          await assertNoHorizontalOverflow(page, `${scheme}-${vp.label}-filtered-empty`);
          await assertZeroAxeViolations(page, `${scheme}-${vp.label}-filtered-empty`);
          await page.screenshot({
            path: path.join(
              SLICE7_SCREENSHOT_DIR,
              `state-2-filtered-empty-${scheme}-${vp.label}.png`,
            ),
          });
        }

        // --- 界面态 3：dense（高密度长列表与大数值态，验证窄屏框内横滚而整页无横向滚动条） ---
        await setScenarioCookie(ctx, "dense");
        await page.setViewportSize({ width: 1440, height: 900 });
        await page.goto("/console/keys", { waitUntil: "domcontentloaded" });
        await expect(
          page.getByText("高并发微服务工作负载网关凭证组 #1 (Region-AP-Northeast)"),
        ).toBeVisible();
        for (const vp of VIEWPORTS) {
          await page.setViewportSize({ width: vp.width, height: vp.height });
          await assertNoHorizontalOverflow(page, `${scheme}-${vp.label}-dense`);
          await assertZeroAxeViolations(page, `${scheme}-${vp.label}-dense`);
          await page.screenshot({
            path: path.join(SLICE7_SCREENSHOT_DIR, `state-3-dense-${scheme}-${vp.label}.png`),
          });
        }

        // --- 界面态 4：degraded（部分上游密钥冷却异常降级态） ---
        await setScenarioCookie(ctx, "degraded");
        await page.setViewportSize({ width: 1440, height: 900 });
        await page.goto("/console/admin/channels", { waitUntil: "domcontentloaded" });
        await expect(page.getByText("Upstream 429 rate_limit_exceeded")).toBeVisible();
        for (const vp of VIEWPORTS) {
          await page.setViewportSize({ width: vp.width, height: vp.height });
          await assertNoHorizontalOverflow(page, `${scheme}-${vp.label}-degraded`);
          await assertZeroAxeViolations(page, `${scheme}-${vp.label}-degraded`);
          await page.screenshot({
            path: path.join(SLICE7_SCREENSHOT_DIR, `state-4-degraded-${scheme}-${vp.label}.png`),
          });
        }
        // 恢复共享 Mock 主力渠道第 2 把密钥健康状态，保持后续用例零污染
        const bootRes = await request.get("/console/api/bootstrap");
        if (bootRes.ok()) {
          const bootJson = (await bootRes.json()) as { session: { csrfToken: string } };
          await request.post(
            "/console/api/admin/channels/ch_openai_primary/keys/chk_oa_2/clear-cooldown",
            { headers: { "x-csrf-token": bootJson.session.csrfToken } },
          );
        }

        // --- 界面态 5：offline（首次无缓存断网 / 503 门禁重试态） ---
        const offlinePage = await ctx.newPage();
        const offlineDiag = attachStrictDiagnostics(offlinePage, {
          allowExpectedStatuses: [503],
        });
        await setScenarioCookie(ctx, "offline");
        await offlinePage.goto("/console/overview", { waitUntil: "domcontentloaded" });
        await expect(
          offlinePage.getByRole("heading", { name: "暂时无法连接管控面" }),
        ).toBeVisible();
        for (const vp of VIEWPORTS) {
          await offlinePage.setViewportSize({ width: vp.width, height: vp.height });
          await assertNoHorizontalOverflow(offlinePage, `${scheme}-${vp.label}-offline`);
          await assertZeroAxeViolations(offlinePage, `${scheme}-${vp.label}-offline`);
          await offlinePage.screenshot({
            path: path.join(SLICE7_SCREENSHOT_DIR, `state-5-offline-${scheme}-${vp.label}.png`),
          });
        }
        expect(offlineDiag.consoleErrors).toEqual([]);
        expect(offlineDiag.externalRequests).toEqual([]);
        await offlinePage.close();

        // --- 界面态 6：session-expired（未登录 / 会话失效门禁态） ---
        const authGatePage = await ctx.newPage();
        const authDiag = attachStrictDiagnostics(authGatePage, {
          allowExpectedStatuses: [401],
        });
        await setScenarioCookie(ctx, "session-expired");
        await authGatePage.goto("/console/overview", { waitUntil: "domcontentloaded" });
        await expect(authGatePage.getByRole("heading", { name: "登录控制台" })).toBeVisible();
        for (const vp of VIEWPORTS) {
          await authGatePage.setViewportSize({ width: vp.width, height: vp.height });
          await assertNoHorizontalOverflow(authGatePage, `${scheme}-${vp.label}-session-expired`);
          await assertZeroAxeViolations(authGatePage, `${scheme}-${vp.label}-session-expired`);
          await authGatePage.screenshot({
            path: path.join(
              SLICE7_SCREENSHOT_DIR,
              `state-6-session-expired-${scheme}-${vp.label}.png`,
            ),
          });
        }
        expect(authDiag.consoleErrors).toEqual([]);
        expect(authDiag.externalRequests).toEqual([]);
        await authGatePage.close();

        expect(diag.consoleErrors).toEqual([]);
        expect(diag.externalRequests).toEqual([]);
      } finally {
        await ctx.close();
      }
    });
  }
});
