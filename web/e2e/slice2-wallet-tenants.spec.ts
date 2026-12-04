import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

function parseDisplayedUsdToCents(text: string): number {
  const cleaned = text.replace(/[^0-9.-]/g, "");
  const num = Number.parseFloat(cleaned);
  return Math.round(num * 100);
}

test.describe("Slice 2 Wallet & Tenants — 兑换码核销、14 日像素趋势、管理员批量发券/调额与自身禁用保护", () => {
  test("管理员批量签发面额兑换码、手动调额、自身禁用按钮键盘可达，及总览页兑换码即时核销与 409/400 防护", async ({
    page,
  }) => {
    const consoleErrors: string[] = [];
    page.on("console", (msg) => {
      if (msg.type() === "error") {
        const text = msg.text();
        // 排除本用例显式触发的 409 已核销与 400 无效码预期 HTTP 状态日志
        if (!text.includes("status of 409") && !text.includes("status of 400")) {
          consoleErrors.push(text);
        }
      }
    });
    page.on("pageerror", (err) => consoleErrors.push(err.message));

    await page.emulateMedia({ reducedMotion: "reduce" });

    // 1. 进入管理端「租户与券码治理」页
    await page.goto("/console/admin/tenants");
    await expect(page.getByRole("heading", { name: "租户与券码治理", level: 1 })).toBeVisible();
    await expect(page.getByRole("heading", { name: "租户账户与准入治理" })).toBeVisible();

    // 验证管理端全屏仅 1 个落日渐变主按钮 (bg-cta)
    expect(await page.locator("button.bg-cta, a.bg-cta").count()).toBe(1);

    // 2. 验证管理员自身禁用按钮置灰且原因通过旁置说明与键盘聚焦 Tooltip 双重可达
    const adminRow = page.locator("tr", { hasText: "不可禁用当前登录管理员" });
    await expect(adminRow).toBeVisible();
    await expect(adminRow.getByText("admin@pilot.local")).toBeVisible();

    const selfDisableBtn = adminRow.getByRole("button", {
      name: "停用账号：不可禁用当前登录管理员",
    });
    await expect(selfDisableBtn).toBeDisabled();

    // 真实键盘 Tab 从前序按钮移入外层 tabIndex={0} 触发器并唤醒 Radix Tooltip
    const focusableTrigger = selfDisableBtn.locator("..");
    await adminRow.getByRole("button", { name: "手动调额" }).focus();
    await page.keyboard.press("Tab");
    await expect(focusableTrigger).toBeFocused();
    await expect(
      page
        .locator('[data-slot="tooltip-content"]')
        .filter({ hasText: "停用账号：不可禁用当前登录管理员" }),
    ).toBeVisible();

    // 3. 搜索过滤租户（含尾随空格安全）并对普通租户执行手动正负 USD 调额
    const searchInput = page.getByRole("searchbox", {
      name: "按租户邮箱、显示名称或 ID 搜索",
    });
    await searchInput.fill("alice ");
    await expect(adminRow).toHaveCount(0);
    const aliceRow = page.getByRole("row", { name: /Alice Chen/ });
    await expect(aliceRow).toBeVisible();

    const beforeAliceUsdText = await aliceRow.locator("td").nth(2).innerText();
    const beforeAliceCents = parseDisplayedUsdToCents(beforeAliceUsdText);

    await aliceRow.getByRole("button", { name: "手动调额" }).click();
    const adjustDialog = page.getByRole("dialog", { name: "手动调整租户可用余额" });
    await expect(adjustDialog).toBeVisible();

    const usdDraftInput = adjustDialog.getByLabel("正负调额金额 (USD)");
    // 验证半输入安全草稿：输入单独负号不会跳回 0
    await usdDraftInput.fill("-");
    await expect(usdDraftInput).toHaveValue("-");

    await usdDraftInput.fill("+7.25");
    await adjustDialog.getByLabel("调额原因备注").fill("E2E 线下预付款调增验收");
    await adjustDialog.getByRole("button", { name: "确认写入调额" }).click();
    await expect(adjustDialog).toBeHidden();

    await expect
      .poll(async () => parseDisplayedUsdToCents(await aliceRow.locator("td").nth(2).innerText()))
      .toBe(beforeAliceCents + 725);

    // 清空租户搜索词恢复完整列表
    await page.getByRole("button", { name: "清除租户搜索词" }).click();
    await expect(adminRow).toBeVisible();

    // 4. 管理员批量签发 2 张 $12.50 面额兑换码并一键复制
    await page.getByLabel("签发张数 (1–50)").fill("2");
    await page.getByLabel("单张面额 (USD)").fill("12.50");
    await page.getByLabel("批次标签").fill("E2E-SLICE2");
    await page.getByLabel("有效天数（可选）").fill("30");
    await page.getByRole("button", { name: "批量签发兑换码" }).click();

    await expect(page.getByText("最新签发 2 张")).toBeVisible();
    const issuedPreText = await page.locator("pre code").first().innerText();
    const issuedCodes = issuedPreText
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean);
    expect(issuedCodes).toHaveLength(2);
    const firstFreshCode = issuedCodes[0] ?? "";
    expect(firstFreshCode.length).toBeGreaterThan(4);

    await page.getByRole("button", { name: "一键复制全部券码" }).click();
    await expect(page.getByRole("button", { name: "已复制全部" })).toBeVisible();

    // 在右侧台账切换至「未核销」标签核验新签发券码可见且标有「未核销」徽标
    const ledgerSection = page.locator("section", { hasText: "券码台账与核销追踪" });
    await ledgerSection.getByRole("radio", { name: /未核销/ }).click();
    const codeRow = ledgerSection.locator("tr", { hasText: firstFreshCode });
    await expect(codeRow).toBeVisible();
    await expect(codeRow.getByText("未核销")).toBeVisible();

    // 管理端页面 Axe WCAG 2.1 AA 审计
    const tenantsAxe = await new AxeBuilder({ page })
      .withTags(["wcag2a", "wcag2aa"])
      .analyze();
    expect(tenantsAxe.violations).toEqual([]);

    // 5. 切至用户「总览与钱包」页核销刚签发的兑换码
    await page.getByRole("navigation", { name: "控制台主导航" }).getByRole("link", { name: /总览与钱包/ }).click();
    await expect(page).toHaveURL(/\/console\/overview$/);
    await expect(page.getByRole("heading", { name: "当前账户实时可用余额" })).toBeVisible();

    // 验证总览页仅 1 个落日渐变主按钮 (bg-cta) 且存在 32 格 SunsetPixelMeter
    expect(await page.locator("button.bg-cta, a.bg-cta").count()).toBe(1);
    await expect(
      page.getByRole("meter", { name: "当前可用余额占累计充值剩余比例" }),
    ).toBeVisible();

    const heroBalanceLocator = page.locator(".text-hero");
    await expect(heroBalanceLocator).toHaveCount(1);
    const beforeWalletCents = parseDisplayedUsdToCents(await heroBalanceLocator.innerText());

    // 小写加首尾空白填入兑换码 -> 自动规范化为大写无空格
    const redeemInput = page.getByLabel("面额兑换码");
    await redeemInput.fill(`  ${firstFreshCode.toLowerCase()}  `);
    await expect(redeemInput).toHaveValue(firstFreshCode);

    await page.getByRole("button", { name: "立即核销充值" }).click();

    // 验证主卡余额即时增长 $12.50，且钱包账本流水表立即出现该单号记录
    await expect
      .poll(async () => parseDisplayedUsdToCents(await heroBalanceLocator.innerText()))
      .toBe(beforeWalletCents + 1250);

    const walletLedgerSection = page.locator("section", { hasText: "钱包账本流水" });
    await expect(walletLedgerSection.getByText(firstFreshCode)).toBeVisible();

    // 6. 重复核销同一枚兑换码 -> 409 CONFLICT_ALREADY_USED 行内红字提示
    await redeemInput.fill(firstFreshCode);
    await page.getByRole("button", { name: "立即核销充值" }).click();
    await expect(
      page.getByRole("alert").filter({ hasText: "CONFLICT_ALREADY_USED" }),
    ).toBeVisible();

    // 7. 输入无效兑换码 -> 400 CODE_INVALID 行内红字提示
    await redeemInput.fill("RDM-NOT-EXIST-0000");
    await page.getByRole("button", { name: "立即核销充值" }).click();
    await expect(
      page.getByRole("alert").filter({ hasText: "CODE_INVALID" }),
    ).toBeVisible();

    // 8. 验证 14 日消费趋势切换「请求数 / 消费额」零报错
    const trendSection = page.locator("section", { hasText: "最近 14 日消费与请求趋势" });
    await trendSection.getByRole("radio", { name: "请求数" }).click();
    await expect(
      trendSection.getByRole("img", { name: "最近 14 日每日代理请求数像素柱状图" }),
    ).toBeVisible();

    expect(consoleErrors).toEqual([]);
  });

  for (const theme of ["light", "dark"] as const) {
    test(`[${theme}] empty 空态下累计充值为 0 时优雅展示 —（零 NaN）、趋势凹面空态与双主题 Axe AA`, async ({
      context,
      page,
    }) => {
      const consoleErrors: string[] = [];
      page.on("console", (msg) => {
        if (msg.type() === "error") consoleErrors.push(msg.text());
      });
      page.on("pageerror", (err) => consoleErrors.push(err.message));

      await page.addInitScript((initialTheme: "light" | "dark") => {
        window.localStorage.setItem("app_theme", initialTheme);
      }, theme);
      await context.addCookies([
        {
          name: "pilot_mock_scenario",
          value: "empty",
          domain: "127.0.0.1",
          path: "/console",
        },
      ]);
      await page.emulateMedia({ reducedMotion: "reduce" });

      await page.goto("/console/overview");
      await expect(page.getByRole("heading", { name: "当前账户实时可用余额" })).toBeVisible();
      await expect(page.getByText("暂无账本收支流水")).toBeVisible();
      await expect(page.getByText("NO DATA")).toBeVisible();

      const meter = page.getByRole("meter", { name: "当前可用余额占累计充值剩余比例" });
      await expect(meter).toHaveAttribute("aria-valuetext", "暂无数据");

      const bodyText = await page.locator("body").innerText();
      expect(bodyText).not.toContain("NaN");
      expect(bodyText).not.toContain("undefined");

      const axe = await new AxeBuilder({ page })
        .withTags(["wcag2a", "wcag2aa"])
        .analyze();
      expect(axe.violations).toEqual([]);
      expect(consoleErrors).toEqual([]);
    });
  }
});
