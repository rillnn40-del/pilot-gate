import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

test.describe("Slice 1 Auth & AppShell — 登录/邀请码开户、常驻壳层、快捷键守卫、窄屏抽屉与双主题 Axe 验收", () => {
  for (const theme of ["light", "dark"] as const) {
    test(`[${theme}] 未登录门禁、401 错密原地提示、双栏登录视觉契约与 WCAG AA 审计`, async ({
      page,
    }) => {
      const consoleErrors: string[] = [];
      page.on("console", (msg) => {
        if (msg.type() === "error") {
          const text = msg.text();
          // 排除预期内的未登录/错密 401 网络层状态提示，其余任何 JS/CSP/5xx 报错均严格拦截
          if (!text.includes("status of 401")) {
            consoleErrors.push(text);
          }
        }
      });
      page.on("pageerror", (err) => consoleErrors.push(err.message));

      await page.addInitScript((initialTheme: "light" | "dark") => {
        window.localStorage.setItem("app_theme", initialTheme);
      }, theme);
      await page.emulateMedia({ reducedMotion: "reduce" });

      // 先从已登录默认会话执行真实退出，再硬刷新验证首屏 401 SESSION_EXPIRED 未登录门禁
      await page.goto("/console/");
      await page.getByRole("button", { name: "退出登录" }).click();
      await expect(page.getByRole("heading", { name: "登录控制台" })).toBeVisible();

      await page.reload();
      await expect(page.getByRole("heading", { name: "登录控制台" })).toBeVisible();

      // 验证左侧主视觉区在浅色与深色主题下均固定暖黑深色底 (#0f0d0b = rgb(15, 13, 11))
      const heroBg = await page
        .getByRole("complementary", { name: "Pilot Gate 产品定位说明" })
        .evaluate((el) => getComputedStyle(el).backgroundColor);
      expect(heroBg).toBe("rgb(15, 13, 11)");

      // 验证登录页全屏仅 1 个落日渐变主按钮 (bg-cta)
      const ctaCount = await page.locator("button.bg-cta, a.bg-cta").count();
      expect(ctaCount).toBe(1);

      // 1. 输入错误密码 -> 401 INVALID_CREDENTIALS 原地红字提示，保留已填邮箱且无死循环
      await page.getByLabel("邮箱地址").fill("admin@pilot.local");
      await page.getByLabel("登录密码").fill("wrong-password-999");
      await page.getByRole("button", { name: "登录进入工作台" }).click();

      await expect(page.getByRole("alert").filter({ hasText: "邮箱或密码不正确" })).toBeVisible();
      await expect(page.getByLabel("邮箱地址")).toHaveValue("admin@pilot.local");

      // 2. 登录页双主题 Axe WCAG 2.1 AA 审计
      const authAxe = await new AxeBuilder({ page })
        .withTags(["wcag2a", "wcag2aa"])
        .analyze();
      expect(authAxe.violations).toEqual([]);

      // 3. 正确登录管理员 -> 1 RTT 直接进入常驻壳层 /console/overview
      await page.getByLabel("登录密码").fill("pilot-admin-123");
      await page.getByRole("button", { name: "登录进入工作台" }).click();

      await expect(page.getByRole("heading", { name: "总览与钱包", level: 1 })).toBeVisible();
      await expect(page.getByRole("heading", { name: "当前账户实时可用余额" })).toBeVisible();

      // 常驻壳层双主题 Axe WCAG 2.1 AA 审计
      const shellAxe = await new AxeBuilder({ page })
        .withTags(["wcag2a", "wcag2aa"])
        .analyze();
      expect(shellAxe.violations).toEqual([]);
      expect(consoleErrors).toEqual([]);
    });
  }

  test("真实登出、邀请码大写开户、普通租户 RBAC 导航收敛与直接访问 /admin/* 的 403 守卫", async ({
    page,
    request,
  }) => {
    // 通过管理端接口动态签发一枚全新一次性邀请码，确保重复跑 E2E 幂等不冲突
    const bootRes = await request.get("/console/api/bootstrap");
    expect(bootRes.ok()).toBe(true);
    const bootJson = (await bootRes.json()) as { session: { csrfToken: string } };
    const inviteRes = await request.post("/console/api/admin/codes/invites", {
      headers: { "x-csrf-token": bootJson.session.csrfToken },
      data: { count: 1, note: "E2E Onboarding" },
    });
    expect(inviteRes.status()).toBe(201);
    const inviteJson = (await inviteRes.json()) as { codes: Array<{ code: string }> };
    const freshCode = inviteJson.codes[0]?.code ?? "PILOT-INV-2026A";

    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto("/console/overview");
    await expect(page.getByRole("heading", { name: "总览与钱包", level: 1 })).toBeVisible();

    // 点击侧栏真实「退出登录」按钮（验证 POST /api/auth/logout 204 空体及会话清理）
    await page.getByRole("button", { name: "退出登录" }).click();
    await expect(page.getByRole("heading", { name: "登录控制台" })).toBeVisible();

    // 切换至「凭邀请码开户」，小写加空格输入邀请码应自动大写去空
    await page.getByRole("radio", { name: "凭邀请码开户" }).click();
    await expect(page.getByRole("heading", { name: "凭邀请码开通账号" })).toBeVisible();

    const inviteInput = page.getByLabel("一次性邀请码");
    await inviteInput.fill(` ${freshCode.toLowerCase()} `);
    await expect(inviteInput).toHaveValue(freshCode);

    const uniqueEmail = `e2e.${Date.now()}@pilot.local`;
    await page.getByLabel("邮箱地址").fill(uniqueEmail);
    await page.getByLabel("显示名称").fill("E2E Tenant");
    await page.getByLabel("设置密码").fill("tenant-pass-1234");
    await page.getByRole("button", { name: "核销邀请码并开户" }).click();

    // 开户成功自动进入工作台，侧栏显示 USER 且隐藏「系统治理」菜单
    await expect(page.getByRole("heading", { name: "总览与钱包", level: 1 })).toBeVisible();
    const desktopNav = page.getByRole("navigation", { name: "控制台主导航" });
    await expect(desktopNav.getByRole("link", { name: /我的 API Keys/ })).toBeVisible();
    await expect(desktopNav.getByRole("link", { name: /上游渠道与号池/ })).toHaveCount(0);

    // 普通用户地址栏直访 /console/admin/channels 时优雅显示 403 提示而非崩溃或踢出登录
    await page.goto("/console/admin/channels");
    await expect(page.getByRole("heading", { name: "当前账号无系统治理权限" })).toBeVisible();
    await page.getByRole("link", { name: "返回总览与钱包" }).click();
    await expect(page).toHaveURL(/\/console\/overview$/);
  });

  test("常驻壳层零重建切页、数字键 1–8 / 搜索键 '/' 守卫、命令面板与会话失效集中收场", async ({
    context,
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto("/console/");
    await expect(page).toHaveURL(/\/console\/overview$/);
    await expect(page.getByRole("navigation", { name: "控制台主导航" })).toBeVisible();

    // 标记常驻侧栏 DOM 节点身份，验证切页期间零卸载重建且不出现骨架屏
    await page.locator("aside").first().evaluate((el) => {
      (el as HTMLElement & { __shellSentinel?: string }).__shellSentinel = "persistent_alive";
    });

    // 数字键 '2' 瞬切至 /keys
    await page.keyboard.press("2");
    await expect(page).toHaveURL(/\/console\/keys$/);
    await expect(page.getByRole("heading", { name: "我的 API Keys", level: 1 })).toBeVisible();
    await expect(page.locator("[data-skeleton]")).toHaveCount(0);

    // 按 '/' 聚焦当前页搜索框；焦点在搜索框内输入 '1' 与 '/' 仅录入文本绝不切页
    await page.keyboard.press("/");
    const searchBox = page.getByRole("searchbox", { name: "按子密钥名称或掩码搜索" });
    await expect(searchBox).toBeFocused();
    await page.keyboard.type("1/prod");
    await expect(searchBox).toHaveValue("1/prod");
    await expect(page).toHaveURL(/\/console\/keys$/);

    // Ctrl+K 即使焦点在输入框内也能唤起 14% 顶锚定命令面板，跳转至管理端 /admin/live
    await page.keyboard.press("Control+k");
    const cmdInput = page.getByPlaceholder("搜索视图、主题、轮询间隔或快捷指令…");
    await expect(cmdInput).toBeVisible();
    await cmdInput.fill("实时流量监控");
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/\/console\/admin\/live$/);

    const sentinelStillAlive = await page
      .locator("aside")
      .first()
      .evaluate((el) => (el as HTMLElement & { __shellSentinel?: string }).__shellSentinel);
    expect(sentinelStillAlive).toBe("persistent_alive");

    // 验证断网/503 后台刷新失败保留现有页面与缓存，绝不闪骨架或踢回登录页
    await context.addCookies([
      {
        name: "pilot_mock_scenario",
        value: "offline",
        domain: "127.0.0.1",
        path: "/console",
      },
    ]);
    await page.keyboard.press("Control+k");
    await expect(cmdInput).toBeVisible();
    await cmdInput.fill("立即同步当前数据");
    await page.keyboard.press("Enter");

    await expect(page.getByText("管控面后台同步暂不可达")).toBeVisible();
    await expect(page.getByRole("heading", { name: "实时流量监控大盘" })).toBeVisible();
    await expect(page.locator("[data-skeleton]")).toHaveCount(0);

    // 验证会话过期 (401 SESSION_EXPIRED)：重新打开命令面板并触发后台同步 -> 强制关闭浮层并切回登录页
    await context.addCookies([
      {
        name: "pilot_mock_scenario",
        value: "session-expired",
        domain: "127.0.0.1",
        path: "/console",
      },
    ]);
    await page.keyboard.press("Control+k");
    await expect(cmdInput).toBeVisible();
    await page
      .getByRole("button", { name: "重试同步", includeHidden: true })
      .evaluate((btn: HTMLButtonElement) => btn.click());

    await expect(page.getByRole("heading", { name: "登录控制台" })).toBeVisible();
    await expect(cmdInput).toBeHidden();
  });

  test("窄屏 390px 汉堡按钮唤起左侧 Sheet 导航抽屉且全屏仅 1 处或 0 处 animate-ping", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto("/console/overview");

    await expect(page.getByRole("heading", { name: "总览与钱包", level: 1 })).toBeVisible();
    const pingCount = await page.locator(".animate-ping").count();
    expect(pingCount).toBeLessThanOrEqual(1);

    await page.getByRole("button", { name: "打开导航菜单" }).click();
    const dialog = page.getByRole("dialog", { name: "控制台导航菜单" });
    await expect(dialog).toBeVisible();

    await dialog.getByRole("link", { name: /流式调试台/ }).click();
    await expect(page).toHaveURL(/\/console\/playground$/);
    await expect(dialog).toBeHidden();
  });

  test("Turnstile 启用时渲染、切 Tab 与切主题绝不触发 React removeChild 冲突", async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on("pageerror", (err) => pageErrors.push(err.message));

    await page.addInitScript(() => {
      let seq = 0;
      (
        window as unknown as {
          turnstile?: {
            render: (
              el: HTMLElement,
              opts: { action: string; theme: string; callback: (tok: string) => void },
            ) => string;
            reset: (id: string) => void;
            remove: (id: string) => void;
          };
        }
      ).turnstile = {
        render(el, opts) {
          seq += 1;
          const id = `mock-widget-${seq}`;
          const btn = document.createElement("button");
          btn.type = "button";
          btn.dataset.testid = "mock-turnstile-verify";
          btn.textContent = `verify:${opts.action}:${opts.theme}`;
          btn.addEventListener("click", () => opts.callback(`tok_${opts.action}_${seq}`));
          el.appendChild(btn);
          return id;
        },
        reset() {},
        remove() {},
      };
    });

    await page.route("**/console/", async (route) => {
      const response = await route.fetch();
      const html = (await response.text()).replace(
        'content="__TURNSTILE_SITE_KEY__"',
        'content="0x4AAAAAAA_E2ETestKey"',
      );
      await route.fulfill({ response, body: html });
    });

    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto("/console/");
    await page.getByRole("button", { name: "退出登录" }).click();

    await expect(page.getByRole("heading", { name: "登录控制台" })).toBeVisible();
    await expect(page.getByTestId("mock-turnstile-verify")).toBeVisible();
    await expect(page.getByRole("button", { name: "登录进入工作台" })).toBeDisabled();

    // 完成验证后按钮恢复可点击
    await page.getByTestId("mock-turnstile-verify").click();
    await expect(page.getByRole("button", { name: "登录进入工作台" })).toBeEnabled();

    // 验证通过后切换主题：Widget 重建为新主题，旧 Token 必须立即清空且按钮恢复禁用（防状态撕裂）
    await page.getByRole("radio", { name: "暖黑深色主题" }).click();
    await expect(page.getByTestId("mock-turnstile-verify")).toContainText("verify:login:dark");
    await expect(page.getByRole("button", { name: "登录进入工作台" })).toBeDisabled();

    // 禁用提交按钮不得使用浏览器原生 title 属性（遵循 L2 Radix Tooltip 契约）
    const submitWrapperTitle = await page
      .getByRole("button", { name: "登录进入工作台" })
      .locator("..")
      .getAttribute("title");
    expect(submitWrapperTitle).toBeNull();

    // 切换注册 Tab 与主题，验证反复挂载/卸载零 removeChild 报错
    await page.getByRole("radio", { name: "凭邀请码开户" }).click();
    await expect(page.getByTestId("mock-turnstile-verify")).toContainText("verify:register:dark");
    await page.getByRole("radio", { name: "暖纸浅色主题" }).click();
    await expect(page.getByTestId("mock-turnstile-verify")).toContainText("verify:register:light");
    expect(pageErrors).toEqual([]);
  });

  test("Turnstile 动态脚本首次初始化失败后，点击「重试」可移除坏节点并成功重新加载完成验证", async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on("pageerror", (err) => pageErrors.push(err.message));

    let scriptAttempts = 0;
    await page.route("https://challenges.cloudflare.com/turnstile/v0/api.js*", async (route) => {
      scriptAttempts += 1;
      if (scriptAttempts === 1) {
        // 模拟脚本 200 返回触发 onload 但未挂载 window.turnstile 的异常态
        await route.fulfill({
          status: 200,
          contentType: "application/javascript",
          body: "/* empty payload without window.turnstile */",
        });
        return;
      }
      await route.fulfill({
        status: 200,
        contentType: "application/javascript",
        body: `
          window.turnstile = {
            render(el, opts) {
              const btn = document.createElement("button");
              btn.type = "button";
              btn.dataset.testid = "dynamic-turnstile-verify";
              btn.textContent = "dynamic:" + opts.action + ":" + opts.theme;
              btn.addEventListener("click", () => opts.callback("tok_dynamic_" + opts.action));
              el.appendChild(btn);
              return "dynamic-widget-1";
            },
            reset() {},
            remove() {},
          };
        `,
      });
    });

    await page.route("**/console/", async (route) => {
      const response = await route.fetch();
      const html = (await response.text()).replace(
        'content="__TURNSTILE_SITE_KEY__"',
        'content="0x4AAAAAAA_DynamicKey"',
      );
      await route.fulfill({ response, body: html });
    });

    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto("/console/");
    await page.getByRole("button", { name: "退出登录" }).click();

    // 首次加载异常后应展示错误提示与「重试」按钮
    await expect(page.getByText("安全验证组件加载失败，请检查网络后重试。")).toBeVisible();
    await page.getByRole("button", { name: "重试" }).click();

    // 点击「重试」后必须真正发出第 2 次脚本请求（绝不卡死在旧 script 节点），并渲染可点击验证按钮
    await expect(page.getByTestId("dynamic-turnstile-verify")).toBeVisible();
    expect(scriptAttempts).toBe(2);
    await expect(page.getByRole("button", { name: "登录进入工作台" })).toBeDisabled();

    await page.getByTestId("dynamic-turnstile-verify").click();
    await expect(page.getByRole("button", { name: "登录进入工作台" })).toBeEnabled();
    expect(pageErrors).toEqual([]);
  });
});
