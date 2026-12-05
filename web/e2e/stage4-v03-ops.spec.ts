import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";

function attachConsoleGuard(page: Page, allowedStatuses: number[] = []): string[] {
  const errors: string[] = [];
  page.on("console", (msg) => {
    if (msg.type() === "error") {
      const text = msg.text();
      const allowed =
        !text.includes("Refused to") &&
        allowedStatuses.some((code) => text.includes(`status of ${code}`));
      if (!allowed) {
        errors.push(text);
      }
    }
  });
  page.on("pageerror", (err) => errors.push(err.message));
  return errors;
}

test.describe("Stage 4 v0.3 Ops — 渠道双协议与一键测活、未核销券码作废、租户重置口令与个人改密闭环", () => {
  test.describe.configure({ mode: "serial" });

  test("上游渠道 Anthropic/OpenAI 协议切换、缺省 /v1 提醒、连通性探测模型复制与 Axe AA 审计", async ({
    context,
    page,
    request,
  }) => {
    const consoleErrors = attachConsoleGuard(page);
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await page.emulateMedia({ reducedMotion: "reduce" });

    await page.goto("/console/admin/channels");
    await expect(page.getByRole("heading", { name: "上游渠道与号池", level: 1 })).toBeVisible();

    const primaryCard = page.getByRole("article", { name: "上游渠道 OpenAI US-East 主力池" });
    await expect(primaryCard.getByText("OpenAI", { exact: true })).toBeVisible();

    // 1. 打开新建渠道弹窗：验证 OpenAI 协议下输入无路径 Base URL 触发温和提醒，切换 Anthropic 原生后提醒消失
    const probeChannelName = `E2E Anthropic 原生池 ${Date.now()}`;
    await page.getByRole("button", { name: "新建上游渠道" }).click();
    const createDialog = page.getByRole("dialog", { name: "新建上游渠道" });
    await expect(createDialog).toBeVisible();

    await createDialog.getByLabel("渠道名称").fill(probeChannelName);
    await createDialog.getByLabel("上游 Base URL").fill("https://api.openai.com");
    await expect(
      createDialog.getByText("常见 OpenAI 兼容端点需带 /v1（如 https://api.openai.com/v1）"),
    ).toBeVisible();

    await createDialog.getByRole("radio", { name: "Anthropic 原生" }).click();
    await expect(
      createDialog.getByText("常见 OpenAI 兼容端点需带 /v1（如 https://api.openai.com/v1）"),
    ).toHaveCount(0);

    await createDialog.getByLabel("上游 Base URL").fill("https://api.anthropic.com");
    await createDialog.getByLabel("遵循系统出站代理").click();
    await createDialog.getByLabel("密钥备注标签").fill("Claude Code 主号");
    await createDialog.getByLabel("上游真实密钥").fill("sk-ant-e2e-probe-99887766");
    await createDialog.getByRole("button", { name: "创建上游渠道" }).click();
    await expect(createDialog).toBeHidden();

    // 2. 验证新建卡片展示 Anthropic 与直连徽标，并在详情抽屉执行「测试连通性」及一键复制模型 ID
    const createdCard = page.getByRole("article", { name: `上游渠道 ${probeChannelName}` });
    await expect(createdCard).toBeVisible();
    await expect(createdCard.getByText("Anthropic", { exact: true })).toBeVisible();
    await expect(createdCard.getByText("直连", { exact: true })).toBeVisible();

    try {
      await createdCard.getByRole("button", { name: /配置与号池/ }).click();
      const sheet = page.getByTestId("channel-detail-sheet");
      await expect(sheet).toBeVisible();

      await sheet.getByRole("button", { name: "测试连通性" }).click();
      const probeBox = sheet.getByTestId("channel-probe-result");
      await expect(probeBox).toBeVisible();
      await expect(probeBox.getByText("连通正常")).toBeVisible();
      await expect(probeBox.getByText("HTTP 200")).toBeVisible();

      const modelChip = probeBox.getByRole("button", { name: "复制模型 ID claude-opus-5-5" });
      await expect(modelChip).toBeVisible();
      await modelChip.click();

      const axe = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
      expect(axe.violations).toEqual([]);

      await sheet.getByRole("button", { name: "完成并收起" }).click();
      await expect(sheet).toBeHidden();
    } finally {
      const bootRes = await request.get("/console/api/bootstrap");
      const bootJson = (await bootRes.json()) as { session: { csrfToken: string } };
      const listRes = await request.get("/console/api/admin/channels");
      const listJson = (await listRes.json()) as { channels: Array<{ id: string; name: string }> };
      const target = listJson.channels.find((c) => c.name === probeChannelName);
      if (target) {
        await request.delete(`/console/api/admin/channels/${encodeURIComponent(target.id)}`, {
          headers: { "x-csrf-token": bootJson.session.csrfToken },
        });
      }
    }

    expect(consoleErrors).toEqual([]);
  });

  test("未核销券码一键作废防核销、管理员重置租户密码及左下角个人改密闭环", async ({
    context,
    page,
  }) => {
    const consoleErrors = attachConsoleGuard(page, [400, 401]);
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await page.emulateMedia({ reducedMotion: "reduce" });

    // 1. 签发 1 张面额兑换码并立即执行「作废」，验证状态变为「已作废」且总览页拒绝核销
    await page.goto("/console/admin/tenants");
    await expect(page.getByRole("heading", { name: "租户与券码治理", level: 1 })).toBeVisible();
    await expect(page.getByText("未核销总额")).toBeVisible();

    await page.getByLabel("签发张数 (1–50)").fill("1");
    await page.getByLabel("单张面额 (USD)").fill("5.00");
    await page.getByLabel("批次标签").fill("E2E-REVOKE");
    await page.getByRole("button", { name: "批量签发兑换码" }).click();

    await expect(page.getByText("最新签发 1 张")).toBeVisible();
    const issuedCode = (await page.locator("pre code").first().innerText()).trim();
    expect(issuedCode.length).toBeGreaterThan(4);

    const ledgerSection = page.locator("section", { hasText: "券码台账与核销追踪" });
    const targetRow = ledgerSection.locator("tr", { hasText: issuedCode });
    await expect(targetRow).toBeVisible();
    await targetRow.getByRole("button", { name: `作废兑换码 ${issuedCode}` }).click();
    await expect(targetRow.getByText("已作废")).toBeVisible();

    await ledgerSection.getByRole("radio", { name: /已作废/ }).click();
    await expect(ledgerSection.locator("tr", { hasText: issuedCode })).toBeVisible();
    await ledgerSection.getByRole("radio", { name: /全部/ }).click();

    // 尝试在总览页核销已作废兑换码 -> 400 CODE_INVALID
    await page
      .getByRole("navigation", { name: "控制台主导航" })
      .getByRole("link", { name: /总览与钱包/ })
      .click();
    await page.getByLabel("面额兑换码").fill(issuedCode);
    await page.getByRole("button", { name: "立即核销充值" }).click();
    await expect(page.getByRole("alert").filter({ hasText: "CODE_INVALID" })).toBeVisible();

    // 2. 返回租户管理页重置普通租户 Alice 密码（验证管理员自身行重置密码按钮禁用）
    await page
      .getByRole("navigation", { name: "控制台主导航" })
      .getByRole("link", { name: /租户与券码治理/ })
      .click();

    const adminRow = page.locator("tr", { hasText: "admin@pilot.local" });
    await expect(
      adminRow.getByRole("button", { name: /重置密码：请使用左下角修改登录密码入口/ }),
    ).toBeDisabled();

    const aliceRow = page.getByRole("row", { name: /Alice Chen/ });
    await aliceRow.getByRole("button", { name: "重置密码" }).click();
    const resetDialog = page.getByRole("dialog", { name: "重置租户登录密码" });
    await expect(resetDialog).toBeVisible();

    await resetDialog.getByRole("button", { name: "生成 16 位强口令" }).click();
    const generatedPassword = await resetDialog.getByLabel("新登录密码 (8–128 位)").inputValue();
    expect(generatedPassword).toHaveLength(16);
    await resetDialog.getByRole("button", { name: "确认重置密码" }).click();
    await expect(resetDialog).toBeHidden();

    // 3. 切回总览页后退出管理员，用重置后的强口令登录 Alice，再通过侧栏左下角「修改登录密码」改回原种子口令 pilot-user-123
    await page
      .getByRole("navigation", { name: "控制台主导航" })
      .getByRole("link", { name: /总览与钱包/ })
      .click();
    await expect(page.getByRole("heading", { name: "总览与钱包", level: 1 })).toBeVisible();

    await page.getByRole("button", { name: "退出登录" }).click();
    await expect(page.getByRole("heading", { name: "登录控制台" })).toBeVisible();

    await page.getByLabel("邮箱地址").fill("alice@pilot.local");
    await page.getByLabel("登录密码").fill(generatedPassword);
    await page.getByRole("button", { name: "登录进入工作台" }).click();
    await expect(page.getByRole("heading", { name: "总览与钱包", level: 1 })).toBeVisible();

    await page.getByRole("button", { name: "修改登录密码" }).click();
    const selfPwDialog = page.getByRole("dialog", { name: "修改登录密码" });
    await expect(selfPwDialog).toBeVisible();

    const pwAxe = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
    expect(pwAxe.violations).toEqual([]);

    // 先验证当前密码填错时原地提示且不踢出会话
    await selfPwDialog.getByLabel("当前登录密码").fill("wrong-current-pass");
    await selfPwDialog.getByLabel("新登录密码").fill("pilot-user-123");
    await selfPwDialog.getByLabel("确认新密码").fill("pilot-user-123");
    await selfPwDialog.getByRole("button", { name: "确认修改密码" }).click();
    await expect(selfPwDialog.getByRole("alert").filter({ hasText: "当前密码不正确" })).toBeVisible();

    // 填入正确当前密码，将 Alice 密码恢复为默认种子口令 pilot-user-123
    await selfPwDialog.getByLabel("当前登录密码").fill(generatedPassword);
    await selfPwDialog.getByRole("button", { name: "确认修改密码" }).click();
    await expect(selfPwDialog).toBeHidden();

    // 4. 验证 API Keys 与调试台双协议接口展示（OpenAI + Claude 原生 /v1/messages 与 Anthropic SDK）
    await page
      .getByRole("navigation", { name: "控制台主导航" })
      .getByRole("link", { name: /我的 API Keys/ })
      .click();
    await expect(page.getByText("Anthropic 原生（/v1/messages）")).toBeVisible();
    await expect(page.getByRole("button", { name: "复制 Claude / Anthropic Base URL" })).toBeVisible();

    await page
      .getByRole("navigation", { name: "控制台主导航" })
      .getByRole("link", { name: /流式调试台/ })
      .click();
    await page.getByRole("radio", { name: "Claude cURL" }).click();
    const claudeCurlPre = page.getByLabel("Claude 原生 cURL 接入代码");
    await expect(claudeCurlPre).toContainText("/v1/messages");
    await expect(claudeCurlPre).toContainText("x-api-key:");
    await expect(claudeCurlPre).toContainText("anthropic-version: 2023-06-01");

    await page.getByRole("radio", { name: "Claude SDK" }).click();
    const claudeSdkPre = page.getByLabel("Python Anthropic SDK 接入代码");
    await expect(claudeSdkPre).toContainText("from anthropic import Anthropic");
    await expect(claudeSdkPre).toContainText("client.messages.stream");

    const claudeUiAxe = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
    expect(claudeUiAxe.violations).toEqual([]);

    expect(consoleErrors).toEqual([]);
  });
});
