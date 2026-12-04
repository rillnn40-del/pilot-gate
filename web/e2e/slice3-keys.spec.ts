import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

test.describe("Slice 3 Virtual Keys — 单次明文签发复制、16 格像素配额条、脏表单守卫、412 冲突恢复与 204 吊销闭环", () => {
  test.describe.configure({ mode: "serial" });

  for (const theme of ["light", "dark"] as const) {
    test(`[${theme}] 双主题视觉纪律、16 格 SunsetPixelMeter、empty/filtered-empty 双空态与 WCAG AA 审计`, async ({
      context,
      page,
    }) => {
      const consoleErrors: string[] = [];
      page.on("console", (msg) => {
        if (msg.type() === "error") {
          consoleErrors.push(msg.text());
        }
      });
      page.on("pageerror", (err) => consoleErrors.push(err.message));

      await page.addInitScript((initialTheme: "light" | "dark") => {
        window.localStorage.setItem("app_theme", initialTheme);
      }, theme);
      await page.emulateMedia({ reducedMotion: "reduce" });

      await page.goto("/console/keys");
      await expect(page.getByRole("heading", { name: "我的 API Keys", level: 1 })).toBeVisible();
      await expect(
        page.getByRole("heading", { name: "虚拟子密钥生命周期工作台", level: 2 }),
      ).toBeVisible();

      // 1. 验证全页仅 1 个落日渐变主按钮 (bg-cta)
      const ctaCount = await page.locator("button.bg-cta, a.bg-cta").count();
      expect(ctaCount).toBe(1);

      // 2. 验证种子配额子 Key 渲染行内 16 格 SunsetPixelMeter 且全页无 NaN / undefined
      const mainRow = page.locator("tr", { hasText: "主力研发网关 Key" });
      await expect(mainRow).toBeVisible();
      await expect(mainRow).toContainText("sk-pilot-7f...9c1d");
      await expect(mainRow).toContainText("240");

      const meter = mainRow.getByRole("meter", { name: "主力研发网关 Key 配额使用率" });
      await expect(meter).toBeVisible();
      await expect(meter.locator(":scope > span")).toHaveCount(16);

      const bodyText = await page.locator("body").innerText();
      expect(bodyText).not.toContain("NaN");
      expect(bodyText).not.toContain("undefined");

      // 3. 常态列表双主题 Axe WCAG 2.1 AA 审计
      const tableAxe = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
      expect(tableAxe.violations).toEqual([]);

      // 4. 验证 filtered-empty 筛选无结果空态及 0ms 一键恢复（零骨架屏闪现）
      const searchBox = page.getByRole("searchbox", { name: "按子密钥名称或掩码搜索" });
      await searchBox.fill("__nonexistent_virtual_key_9981__");
      await expect(page.getByTestId("keys-filtered-empty-state")).toBeVisible();
      await expect(
        page.getByRole("heading", { name: "没有匹配当前筛选条件的子 Key" }),
      ).toBeVisible();

      await page.getByRole("button", { name: "清除筛选条件" }).click();
      await expect(mainRow).toBeVisible();
      await expect(page.locator("[data-skeleton]")).toHaveCount(0);

      // 5. 通过会话隔离 Cookie 验证首屏 empty 零数据空态与 WCAG AA
      await context.addCookies([
        {
          name: "pilot_mock_scenario",
          value: "empty",
          domain: "127.0.0.1",
          path: "/console",
        },
      ]);
      await page.reload();
      await expect(page.getByTestId("keys-empty-state")).toBeVisible();
      await expect(page.getByRole("heading", { name: "尚未签发任何虚拟子 Key" })).toBeVisible();
      expect(await page.locator("button.bg-cta, a.bg-cta").count()).toBe(1);

      const emptyAxe = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
      expect(emptyAxe.violations).toEqual([]);
      expect(consoleErrors).toEqual([]);
    });
  }

  test("创建子 Key 单次明文展示复制、有上限 16 格像素条与无上限 '无上限 / —' 对照", async ({
    context,
    page,
    request,
  }) => {
    const consoleErrors: string[] = [];
    page.on("console", (msg) => {
      if (msg.type() === "error") consoleErrors.push(msg.text());
    });
    page.on("pageerror", (err) => consoleErrors.push(err.message));

    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto("/console/keys");
    await expect(
      page.getByRole("heading", { name: "虚拟子密钥生命周期工作台", level: 2 }),
    ).toBeVisible();

    const suffix = Date.now();
    const cappedKeyName = `E2E 限额签发凭证 ${suffix}`;
    const unlimitedKeyName = `E2E 无上限凭证 ${suffix}`;

    // 1. 打开创建弹窗，校验半输入数字草稿清空不回弹 1，设定 $25 配额上限与模型白名单
    await page.getByRole("button", { name: "创建子 Key" }).click();
    const createDialog = page.getByRole("dialog", { name: "创建虚拟子 Key" });
    await expect(createDialog).toBeVisible();

    await createDialog.getByLabel("子密钥备注名称").fill(cappedKeyName);

    const rpmInput = createDialog.getByLabel("RPM 速率上限 (1–10000)");
    await rpmInput.fill("");
    await expect(rpmInput).toHaveValue("");
    await rpmInput.fill("180");
    await rpmInput.blur();
    await expect(rpmInput).toHaveValue("180");

    await createDialog.getByLabel("设定独立配额上限 (USD)").click();
    const quotaInput = createDialog.getByLabel("子密钥累计消耗上限 (USD)");
    await quotaInput.fill("25");
    await quotaInput.blur();

    await createDialog.getByRole("button", { name: "gpt-4o-mini", exact: true }).click();
    await createDialog.getByRole("button", { name: "立即签发子 Key" }).click();

    // 2. 平滑切换至单次明文展示态，核验唯一明文警告、sk-pilot-... 明文与复制交互
    const issuedDialog = page.getByRole("dialog", { name: "虚拟子 Key 已生成" });
    await expect(issuedDialog).toBeVisible();
    await expect(
      issuedDialog.getByText("此密钥仅展示一次，关闭后无法再次查看明文"),
    ).toBeVisible();

    const plaintextInput = issuedDialog.getByLabel("完整虚拟子密钥明文");
    const plaintextKey = await plaintextInput.inputValue();
    expect(plaintextKey).toMatch(/^sk-pilot-[a-z0-9]+$/i);
    expect(plaintextKey.length).toBeGreaterThan(16);

    await issuedDialog.getByRole("button", { name: "复制明文密钥" }).click();
    await expect(issuedDialog.getByRole("button", { name: "已复制明文密钥" })).toBeVisible();

    await issuedDialog.getByRole("button", { name: "我已妥善保存，关闭" }).click();
    await expect(issuedDialog).toBeHidden();

    // 3. 列表行仅显示脱敏掩码（绝不泄露完整明文）并渲染 16 格 SunsetPixelMeter
    const cappedRow = page.locator("tr", { hasText: cappedKeyName });
    await expect(cappedRow).toBeVisible();
    await expect(cappedRow).not.toContainText(plaintextKey);
    await expect(cappedRow).toContainText("$0.00 / $25.00");
    await expect(cappedRow.getByRole("meter")).toHaveCount(1);
    await expect(cappedRow.getByRole("meter").locator(":scope > span")).toHaveCount(16);

    // 4. 再次打开创建弹窗：验证草稿已自动重置，创建无上限子 Key 并校验显示 '无上限 / —'
    await page.getByRole("button", { name: "创建子 Key" }).click();
    await expect(createDialog.getByLabel("子密钥备注名称")).toHaveValue("");
    await createDialog.getByLabel("子密钥备注名称").fill(unlimitedKeyName);
    await createDialog.getByRole("button", { name: "立即签发子 Key" }).click();
    await expect(issuedDialog).toBeVisible();
    await issuedDialog.getByRole("button", { name: "我已妥善保存，关闭" }).click();
    await expect(issuedDialog).toBeHidden();

    const unlimitedRow = page.locator("tr", { hasText: unlimitedKeyName });
    await expect(unlimitedRow).toBeVisible();
    await expect(unlimitedRow).toContainText("无上限 / —");
    await expect(unlimitedRow.getByRole("meter")).toHaveCount(0);

    // 清理本用例新建的两枚测试子 Key，保持共享 MockStore 整洁
    const bootRes = await request.get("/console/api/bootstrap");
    const bootJson = (await bootRes.json()) as { session: { csrfToken: string } };
    const cappedId = await cappedRow.getAttribute("data-key-id");
    const unlimitedId = await unlimitedRow.getAttribute("data-key-id");
    for (const id of [cappedId, unlimitedId]) {
      if (id) {
        const delRes = await request.delete(`/console/api/keys/${id}`, {
          headers: { "x-csrf-token": bootJson.session.csrfToken },
        });
        expect(delRes.status()).toBe(204);
      }
    }

    expect(consoleErrors).toEqual([]);
  });

  test("编辑抽屉脏表单三联反馈、半输入数字草稿、412 冲突恢复（加载最新值 + 强制覆盖）、按 ID 乐观启停与 204 吊销确认", async ({
    page,
    request,
  }) => {
    const consoleErrors: string[] = [];
    page.on("console", (msg) => {
      if (msg.type() === "error") {
        const text = msg.text();
        // 排除本用例预期内触发的乐观锁 412 状态码网络日志，拦截其余任何异常
        if (!text.includes("status of 412")) {
          consoleErrors.push(text);
        }
      }
    });
    page.on("pageerror", (err) => consoleErrors.push(err.message));

    // 预先通过 API 创建一枚本用例专属子 Key，与并行测试完全隔离
    const bootRes = await request.get("/console/api/bootstrap");
    expect(bootRes.ok()).toBe(true);
    const bootJson = (await bootRes.json()) as { session: { csrfToken: string } };
    const csrfToken = bootJson.session.csrfToken;

    const baseKeyName = `E2E 乐观锁演练凭证 ${Date.now()}`;
    const createRes = await request.post("/console/api/keys", {
      headers: { "x-csrf-token": csrfToken },
      data: {
        name: baseKeyName,
        rpmLimit: 120,
        quotaLimitNanoUsd: 10_000_000_000,
        allowedModels: ["gpt-4o-mini"],
        expiresAtMs: null,
      },
    });
    expect(createRes.status()).toBe(201);
    const createdJson = (await createRes.json()) as { key: { id: string; version: number } };
    const targetKeyId = createdJson.key.id;

    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto("/console/keys");

    const initialRow = page.locator(`tr[data-key-id="${targetKeyId}"]`);
    await expect(initialRow).toBeVisible();

    // 1. 打开右侧编辑抽屉，核验未改动初始态：保存按钮禁用且提示“尚未修改任何配置”
    await initialRow.getByRole("button", { name: `编辑子密钥 ${baseKeyName}` }).click();
    const sheet = page.getByRole("dialog", { name: baseKeyName });
    await expect(sheet).toBeVisible();
    await expect(sheet.getByText("尚未修改任何配置")).toBeVisible();
    await expect(sheet.getByRole("button", { name: /保存配置/ })).toBeDisabled();
    await expect(sheet.getByText(/未保存 \d+ 项/)).toHaveCount(0);

    // 2. 修改名称与半输入数字草稿 RPM，核验脏表单三联反馈
    const nameInput = sheet.getByLabel("子密钥备注名称");
    const rpmInput = sheet.getByLabel("RPM 速率限制 (1–10000)");

    const localDraftName1 = `${baseKeyName} [本地草稿]`;
    await nameInput.fill(localDraftName1);

    await rpmInput.fill("");
    await expect(rpmInput).toHaveValue("");
    await rpmInput.fill("360");
    await rpmInput.blur();
    await expect(rpmInput).toHaveValue("360");

    // (a) 头部警告徽标、(b) 已修改小方点、(c) 底部安心栏文案
    await expect(sheet.getByText("未保存 2 项")).toBeVisible();
    await expect(sheet.getByRole("img", { name: "已修改" })).toHaveCount(2);
    await expect(sheet.getByText("后台刷新不会覆盖正在编辑的值")).toBeVisible();
    await expect(sheet.getByRole("button", { name: "保存配置" })).toBeEnabled();

    // 3. 模拟其他会话并发更新服务端至 v2，点击保存触发 412 CONFLICT_STALE_VERSION
    const serverConcurrentName = `${baseKeyName} [服务端 v2]`;
    const concurrentPatch1 = await request.patch(`/console/api/keys/${targetKeyId}`, {
      headers: { "x-csrf-token": csrfToken },
      data: {
        expectedVersion: 1,
        name: serverConcurrentName,
        rpmLimit: 777,
      },
    });
    expect(concurrentPatch1.status()).toBe(200);

    await sheet.getByRole("button", { name: "保存配置" }).click();

    const conflictBanner = sheet.getByTestId("stale-version-conflict-banner");
    await expect(conflictBanner).toBeVisible();
    await expect(conflictBanner).toContainText("v2");
    await expect(conflictBanner).toContainText("777 RPM");

    // 本地草稿完整保留未丢失
    await expect(nameInput).toHaveValue(localDraftName1);
    await expect(rpmInput).toHaveValue("360");

    // 冲突提示态下通过 Axe WCAG AA 审计
    const conflictAxe = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
    expect(conflictAxe.violations).toEqual([]);

    // 4. 动作一：点击「加载最新值」-> 表单对齐服务端 v2 数据且脏标记清零
    await conflictBanner.getByRole("button", { name: "加载最新值" }).click();
    await expect(conflictBanner).toBeHidden();
    await expect(nameInput).toHaveValue(serverConcurrentName);
    await expect(rpmInput).toHaveValue("777");
    await expect(sheet.getByText(/未保存 \d+ 项/)).toHaveCount(0);

    // 5. 动作二：再次修改本地草稿并模拟服务端升至 v3 -> 点击「以最新版本号强制覆盖」成功落盘 v4
    const forcedFinalName = `${baseKeyName} [强制覆盖终态]`;
    await nameInput.fill(forcedFinalName);
    await rpmInput.fill("512");
    await rpmInput.blur();

    const concurrentPatch2 = await request.patch(`/console/api/keys/${targetKeyId}`, {
      headers: { "x-csrf-token": csrfToken },
      data: {
        expectedVersion: 2,
        rpmLimit: 999,
      },
    });
    expect(concurrentPatch2.status()).toBe(200);

    await sheet.getByRole("button", { name: "保存配置" }).click();
    await expect(conflictBanner).toBeVisible();
    await expect(conflictBanner).toContainText("v3");
    await expect(conflictBanner).toContainText("999 RPM");

    await conflictBanner.getByRole("button", { name: "以最新版本号强制覆盖" }).click();
    await expect(sheet).toBeHidden();

    await expect(initialRow).toContainText(forcedFinalName);
    await expect(initialRow).toContainText("512");
    await expect(initialRow).toContainText("v4");

    // 6. 按目标 Key ID 乐观启停切换（零骨架闪回）
    await initialRow.getByRole("switch", { name: `停用子密钥 ${forcedFinalName}` }).click();
    await expect(initialRow).toContainText("已停用");
    await expect(page.locator("[data-skeleton]")).toHaveCount(0);

    await initialRow.getByRole("switch", { name: `启用子密钥 ${forcedFinalName}` }).click();
    await expect(initialRow).toContainText("启用中");

    // 7. 危险确认框吊销 (DELETE 204)：验证弹窗内零品牌渐变按钮、204 成功后关闭并移除该行
    await initialRow.getByRole("button", { name: `吊销子密钥 ${forcedFinalName}` }).click();
    const revokeAlert = page.getByRole("alertdialog", { name: "确认永久吊销虚拟子 Key？" });
    await expect(revokeAlert).toBeVisible();
    await expect(revokeAlert).toContainText(forcedFinalName);
    expect(await revokeAlert.locator(".bg-cta, .bg-sun").count()).toBe(0);

    const revokeAxe = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
    expect(revokeAxe.violations).toEqual([]);

    const deleteResponsePromise = page.waitForResponse(
      (res) =>
        res.url().includes(`/api/keys/${targetKeyId}`) && res.request().method() === "DELETE",
    );
    await revokeAlert.getByRole("button", { name: "确认吊销" }).click();
    const deleteRes = await deleteResponsePromise;
    expect(deleteRes.status()).toBe(204);

    await expect(revokeAlert).toBeHidden();
    await expect(page.locator(`tr[data-key-id="${targetKeyId}"]`)).toHaveCount(0);
    expect(consoleErrors).toEqual([]);
  });
});
