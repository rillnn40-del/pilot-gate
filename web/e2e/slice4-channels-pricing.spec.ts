import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";

function attachUnexpectedErrorCollector(page: Page): string[] {
  const errors: string[] = [];
  page.on("console", (msg) => {
    if (msg.type() === "error") {
      const text = msg.text();
      // 忽略测试中主动触发的 400 (SSRF_BLOCKED) 与 412 (CONFLICT_STALE_VERSION) 预期网络状态提示
      if (!text.includes("status of 400") && !text.includes("status of 412")) {
        errors.push(text);
      }
    }
  });
  page.on("pageerror", (err) => errors.push(err.message));
  return errors;
}

test.describe("Slice 4 Admin Channels & Model Pricing — SSRF 防护、号池冷却解封、抽屉退场保活与定点单价目录", () => {
  for (const theme of ["light", "dark"] as const) {
    test(`[${theme}] 上游渠道单主按钮契约、SSRF 169.254.169.254 拦截保草稿与双主题 WCAG AA 审计`, async ({
      page,
      request,
    }) => {
      const consoleErrors = attachUnexpectedErrorCollector(page);

      await page.addInitScript((initialTheme: "light" | "dark") => {
        window.localStorage.setItem("app_theme", initialTheme);
      }, theme);
      await page.emulateMedia({ reducedMotion: "reduce" });

      await page.goto("/console/admin/channels");
      await expect(page.getByRole("heading", { name: "上游渠道与号池", level: 1 })).toBeVisible();
      await expect(page.getByRole("heading", { name: "上游渠道与加密号池治理" })).toBeVisible();

      // 视觉纪律：全屏有且仅有 1 个落日渐变主按钮 (bg-cta)
      await expect(page.locator("button.bg-cta, a.bg-cta")).toHaveCount(1);

      // 双主题 Axe WCAG 2.1 AA 无障碍审计
      const axeRes = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
      expect(axeRes.violations).toEqual([]);

      // 打开新建上游渠道弹窗，输入云元数据地址 169.254.169.254 触发 400 SSRF_BLOCKED
      const channelName = `E2E SSRF 探测池 (${theme})`;
      const forbiddenUrl = "http://169.254.169.254/latest/meta-data/";
      const rawSecret = `sk-ds-secret-${theme}-99887766`;

      await page.getByRole("button", { name: "新建上游渠道" }).click();
      const dialog = page.getByRole("dialog", { name: "新建上游渠道" });
      await expect(dialog).toBeVisible();

      await dialog.getByLabel("渠道名称").fill(channelName);
      await dialog.getByLabel("上游 Base URL").fill(forbiddenUrl);
      await dialog.getByLabel("模型名称映射（可选）").fill("deepseek-chat = deepseek-v3");
      await dialog.getByLabel("密钥备注标签").fill("Tier-1 主号");
      await dialog.getByLabel("上游真实密钥").fill(rawSecret);

      await dialog.getByRole("button", { name: "创建上游渠道" }).click();

      // 验证 Base URL 下方清晰展示 SSRF 拦截原因，且用户草稿未丢失
      await expect(dialog.getByRole("alert").filter({ hasText: "SSRF_BLOCKED" })).toBeVisible();
      await expect(dialog.getByRole("alert").filter({ hasText: "169.254.0.0/16" })).toBeVisible();
      await expect(dialog.getByLabel("渠道名称")).toHaveValue(channelName);
      await expect(dialog.getByLabel("上游 Base URL")).toHaveValue(forbiddenUrl);

      // 修正为合规 HTTPS 公网地址并成功创建
      await dialog.getByLabel("上游 Base URL").fill("https://api.deepseek.com/v1");
      await dialog.getByRole("button", { name: "创建上游渠道" }).click();
      await expect(dialog).toBeHidden();

      const createdCard = page.getByRole("article", { name: `上游渠道 ${channelName}` });
      await expect(createdCard).toBeVisible();
      await expect(createdCard.getByText("P1")).toBeVisible();
      await expect(createdCard.getByText("1/1 健康")).toBeVisible();
      await expect(createdCard.getByText("deepseek-v3")).toBeVisible();

      // 安全红线：页面任何位置绝不出现刚录入的上游密钥明文
      await expect(page.getByText(rawSecret)).toHaveCount(0);

      // 清理本用例新建渠道，保持并发测试环境干净
      const bootRes = await request.get("/console/api/bootstrap");
      const bootJson = (await bootRes.json()) as { session: { csrfToken: string } };
      const listRes = await request.get("/console/api/admin/channels");
      const listJson = (await listRes.json()) as {
        channels: Array<{ id: string; name: string }>;
      };
      const target = listJson.channels.find((c) => c.name === channelName);
      if (target) {
        await request.delete(`/console/api/admin/channels/${encodeURIComponent(target.id)}`, {
          headers: { "x-csrf-token": bootJson.session.csrfToken },
        });
      }

      expect(consoleErrors).toEqual([]);
    });
  }

  test("号池冷却异常徽标与「一键解封」、抽屉 412 冲突保护、密钥留空保原值与 200ms 退场保活", async ({
    page,
    request,
  }) => {
    const consoleErrors = attachUnexpectedErrorCollector(page);

    const bootRes = await request.get("/console/api/bootstrap");
    expect(bootRes.ok()).toBe(true);
    const bootJson = (await bootRes.json()) as { session: { csrfToken: string } };
    const csrfToken = bootJson.session.csrfToken;

    // 1. 单次通过 ?__scenario=degraded 注入主力池第 2 把密钥的 45s 冷却异常（不写全局 Cookie，确保解封后持久生效）
    const degRes = await request.get("/console/api/admin/channels?__scenario=degraded");
    expect(degRes.ok()).toBe(true);

    // 2. 创建独立测试渠道用于验证右侧抽屉 SSRF、412 冲突、密钥留空保原密文与退场保活
    const isolatedName = `E2E 抽屉治理探针 ${Date.now()}`;
    const createRes = await request.post("/console/api/admin/channels", {
      headers: { "x-csrf-token": csrfToken },
      data: {
        name: isolatedName,
        baseUrl: "https://api.anthropic.com/v1",
        priority: 2,
        weight: 80,
        modelMap: { "claude-3-7-sonnet": "claude-3-7-sonnet-20250219" },
        initialKeys: [{ label: "Tier-5 探针号", secret: "sk-ant-probe-secret-11223344" }],
      },
    });
    expect(createRes.status()).toBe(201);
    const createJson = (await createRes.json()) as {
      channel: { id: string; keys: Array<{ keyMask: string }> };
    };
    const isolatedId = createJson.channel.id;
    const originalMask = createJson.channel.keys[0]?.keyMask ?? "sk-ant-prob...3344";

    try {
      // 不开启 reducedMotion，保留真实 200ms Sheet 退场过渡供 MutationObserver 验证不闪空
      await page.goto("/console/admin/channels");

      // 验证主力渠道卡片展示 1/2 健康、冷却异常警告徽标、剩余秒数与最近错误摘要，并点击「一键解封」
      const primaryCard = page.getByRole("article", { name: "上游渠道 OpenAI US-East 主力池" });
      await expect(primaryCard).toBeVisible();
      await expect(primaryCard.getByText("1/2 健康")).toBeVisible();
      await expect(primaryCard.getByText(/剩余 \d+s/)).toBeVisible();
      await expect(primaryCard.getByText("Upstream 429 rate_limit_exceeded")).toBeVisible();

      await primaryCard.getByRole("button", { name: "一键解封" }).click();
      await expect(primaryCard.getByText("2/2 健康")).toBeVisible();
      await expect(primaryCard.getByText("Upstream 429 rate_limit_exceeded")).toHaveCount(0);

      // 打开独立测试渠道右侧详情抽屉
      const probeCard = page.getByRole("article", { name: `上游渠道 ${isolatedName}` });
      await probeCard.getByRole("button", { name: /配置与号池/ }).click();

      const sheet = page.getByTestId("channel-detail-sheet");
      await expect(sheet).toBeVisible();
      await expect(sheet.getByRole("heading", { name: isolatedName })).toBeVisible();

      // 抽屉内编辑 Base URL 触发 400 SSRF_BLOCKED，验证错误原因展示且草稿保留，随后点击「还原修改」
      const baseUrlInput = sheet.getByLabel(/上游 Base URL/);
      await baseUrlInput.fill("http://169.254.169.254/latest/meta-data/");
      await expect(sheet.getByText(/未保存 1 项/)).toBeVisible();
      await sheet.getByRole("button", { name: "保存配置" }).click();
      await expect(sheet.getByRole("alert").filter({ hasText: "SSRF_BLOCKED" })).toBeVisible();
      await expect(baseUrlInput).toHaveValue("http://169.254.169.254/latest/meta-data/");

      await sheet.getByRole("button", { name: "还原修改" }).click();
      await expect(baseUrlInput).toHaveValue("https://api.anthropic.com/v1");

      // 模拟并发修改触发 412 CONFLICT_STALE_VERSION 冲突提示条，并执行「强制覆盖」
      const overwrittenName = `${isolatedName} (覆盖后)`;
      await sheet.getByLabel(/渠道名称/).fill(overwrittenName);
      await expect(sheet.getByText(/未保存 1 项/)).toBeVisible();

      const externalPatch = await request.patch(
        `/console/api/admin/channels/${encodeURIComponent(isolatedId)}`,
        {
          headers: { "x-csrf-token": csrfToken },
          data: { expectedVersion: 1, weight: 95 },
        },
      );
      expect(externalPatch.status()).toBe(200);

      await sheet.getByRole("button", { name: "保存配置" }).click();
      await expect(
        sheet.getByRole("alert").filter({ hasText: "CONFLICT_STALE_VERSION" }),
      ).toBeVisible();
      await expect(sheet.getByLabel(/渠道名称/)).toHaveValue(overwrittenName);

      await sheet.getByRole("button", { name: "强制覆盖" }).click();
      await expect(sheet.getByRole("heading", { name: overwrittenName })).toBeVisible();

      // 验证密钥编辑：密钥框留空仅修改备注标签时，保留原加密密钥与脱敏掩码不变
      await sheet.getByRole("button", { name: /编辑密钥 Tier-5 探针号/ }).click();
      const rotateInput = sheet.getByLabel("轮换上游密钥（可选）");
      await expect(rotateInput).toHaveAttribute("placeholder", "留空则不修改已加密存储的原密钥");
      await sheet.getByLabel("更新备注标签").fill("Tier-5 探针已改名");
      await sheet.getByRole("button", { name: "保存密钥变更" }).click();
      await expect(sheet.getByText("Tier-5 探针已改名")).toBeVisible();
      await expect(sheet.getByText(originalMask)).toBeVisible();

      // 验证抽屉退场保活：挂载属性观察器记录 data-state="closed" 退场瞬间的真实 DOM 内容，证明零闪空
      await page.evaluate((expectedHeading: string) => {
        const el = document.querySelector("[data-testid='channel-detail-sheet']");
        const win = window as Window & {
          __sheetClosedSnapshot?: { state: string | null; hasHeading: boolean; textLen: number };
        };
        if (!el) return;
        const obs = new MutationObserver(() => {
          if (el.getAttribute("data-state") === "closed") {
            const text = el.textContent ?? "";
            win.__sheetClosedSnapshot = {
              state: el.getAttribute("data-state"),
              hasHeading: text.includes(expectedHeading),
              textLen: text.length,
            };
            obs.disconnect();
          }
        });
        obs.observe(el, { attributes: true, attributeFilter: ["data-state"] });
      }, overwrittenName);

      await sheet.getByRole("button", { name: "完成并收起" }).click();
      await expect(sheet).toBeHidden();

      const closedSnapshot = await page.evaluate(() => {
        return (
          window as Window & {
            __sheetClosedSnapshot?: { state: string | null; hasHeading: boolean; textLen: number };
          }
        ).__sheetClosedSnapshot;
      });
      expect(closedSnapshot).toBeDefined();
      expect(closedSnapshot?.state).toBe("closed");
      expect(closedSnapshot?.hasHeading).toBe(true);
      expect((closedSnapshot?.textLen ?? 0) > 50).toBe(true);

      expect(consoleErrors).toEqual([]);
    } finally {
      await request.delete(`/console/api/admin/channels/${encodeURIComponent(isolatedId)}`, {
        headers: { "x-csrf-token": csrfToken },
      });
    }
  });

  test("模型定价目录：NumericDraftInput 小数 0.15 不吞 '0.'、parseUsdToNano 无损纳美元新增修改、乐观启停与删除", async ({
    page,
  }) => {
    const consoleErrors = attachUnexpectedErrorCollector(page);
    await page.emulateMedia({ reducedMotion: "reduce" });

    await page.goto("/console/admin/pricing");
    await expect(page.getByRole("heading", { name: "模型定价目录", level: 1 })).toBeVisible();
    await expect(page.getByRole("heading", { name: "逻辑模型定价目录" })).toBeVisible();

    // 视觉纪律与无障碍审计：唯一落日主按钮 + Axe 0 违规
    await expect(page.locator("button.bg-cta, a.bg-cta")).toHaveCount(1);
    const axeRes = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
    expect(axeRes.violations).toEqual([]);

    // 打开新增模型定价弹窗
    const testModelId = `e2e-nano-${Date.now()}`;
    await page.getByRole("button", { name: "新增模型定价" }).click();
    const dialog = page.getByRole("dialog", { name: "新增模型定价" });
    await expect(dialog).toBeVisible();

    await dialog.getByLabel("逻辑模型标识 (modelId)").fill(testModelId);
    await dialog.getByLabel("显示名称").fill("E2E 定点计费测试模型");

    // 核心微交互断言：全选删空不弹回 0，逐字符输入 "0." 绝不吞小数点，继续输入 "15" 折算 150,000,000 nano-USD
    const inputUsd = dialog.getByLabel("输入单价 (USD / 1M Tokens)");
    await inputUsd.fill("");
    await expect(inputUsd).toHaveValue("");
    await inputUsd.pressSequentially("0.");
    await expect(inputUsd).toHaveValue("0.");
    await inputUsd.pressSequentially("15");
    await expect(inputUsd).toHaveValue("0.15");
    await inputUsd.blur();
    await expect(dialog.getByText("= 150,000,000 nano-USD")).toBeVisible();

    // 验证经典 IEEE-754 陷阱值 19.99 经 parseUsdToNano 精确折算为 19,990,000,000 nano-USD
    const outputUsd = dialog.getByLabel("输出单价 (USD / 1M Tokens)");
    await outputUsd.fill("19.99");
    await outputUsd.blur();
    await expect(dialog.getByText("= 19,990,000,000 nano-USD")).toBeVisible();

    await dialog.getByRole("button", { name: "创建模型定价" }).click();
    await expect(dialog).toBeHidden();

    // 验证新行展示单价与精确整数纳美元
    const row = page.locator("tr", { hasText: testModelId });
    await expect(row).toBeVisible();
    await expect(row.getByText("$0.15")).toBeVisible();
    await expect(row.getByText("150,000,000 nano")).toBeVisible();
    await expect(row.getByText("$19.99")).toBeVisible();
    await expect(row.getByText("19,990,000,000 nano")).toBeVisible();

    // 编辑修改输入单价为 0.35 USD / 1M -> 350,000,000 nano
    await row.getByRole("button", { name: `编辑模型 ${testModelId}` }).click();
    const editDialog = page.getByRole("dialog", { name: "编辑模型单价" });
    await expect(editDialog).toBeVisible();
    const editInputUsd = editDialog.getByLabel("输入单价 (USD / 1M Tokens)");
    await editInputUsd.fill("0.35");
    await editInputUsd.blur();
    await expect(editDialog.getByText("= 350,000,000 nano-USD")).toBeVisible();
    await editDialog.getByRole("button", { name: "保存定价修改" }).click();
    await expect(editDialog).toBeHidden();

    await expect(row.getByText("$0.35")).toBeVisible();
    await expect(row.getByText("350,000,000 nano")).toBeVisible();

    // 按 modelId 乐观切换启用状态
    await row.getByRole("switch", { name: `启用模型 ${testModelId}` }).click();
    await expect(row.getByText("已停用")).toBeVisible();

    // 危险确认删除该测试模型，保持目录洁净
    await row.getByRole("button", { name: `删除模型 ${testModelId}` }).click();
    const alertDialog = page.getByRole("alertdialog", { name: "确认删除模型定价？" });
    await expect(alertDialog).toBeVisible();
    await alertDialog.getByRole("button", { name: "确认删除模型" }).click();
    await expect(alertDialog).toBeHidden();
    await expect(row).toHaveCount(0);

    expect(consoleErrors).toEqual([]);
  });

  test("标准租户访问 /admin/channels 与 /admin/pricing 时由 AdminRoleGuard 拦截，零管理端 API 403 请求", async ({
    page,
  }) => {
    const consoleErrors = attachUnexpectedErrorCollector(page);
    await page.emulateMedia({ reducedMotion: "reduce" });

    const loginRes = await page.request.post("/console/api/auth/login", {
      headers: { Origin: "http://127.0.0.1:4173" },
      data: {
        email: "alice@pilot.local",
        password: "pilot-user-123",
      },
    });
    expect(loginRes.status()).toBe(200);

    const adminApiHits: string[] = [];
    page.on("request", (req) => {
      const url = req.url();
      if (url.includes("/console/api/admin/channels") || url.includes("/console/api/admin/pricings")) {
        adminApiHits.push(url);
      }
    });

    for (const restrictedPath of ["/console/admin/channels", "/console/admin/pricing"]) {
      await page.goto(restrictedPath);
      await expect(page.getByRole("heading", { name: "当前账号无系统治理权限" })).toBeVisible();
      await expect(page.getByRole("main").getByText("alice@pilot.local")).toBeVisible();
    }

    expect(adminApiHits).toEqual([]);
    expect(consoleErrors).toEqual([]);
  });
});
