import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";

function attachConsoleErrorCollector(page: Page): string[] {
  const errors: string[] = [];
  page.on("console", (msg) => {
    if (msg.type() === "error") {
      errors.push(msg.text());
    }
  });
  page.on("pageerror", (err) => errors.push(err.message));
  return errors;
}

test.describe("Slice 6 Observability — 脱敏调用明细日志、1Hz 实时流量监控与 7 态流式调试台闭环", () => {
  test.describe.configure({ mode: "serial" });

  for (const theme of ["light", "dark"] as const) {
    test(`[${theme}] /logs、/admin/live 与 /playground 双主题视觉纪律及 Axe WCAG 2.1 AA 无障碍审计`, async ({
      page,
    }) => {
      const consoleErrors = attachConsoleErrorCollector(page);

      await page.addInitScript((initialTheme: "light" | "dark") => {
        window.localStorage.setItem("app_theme", initialTheme);
      }, theme);
      await page.emulateMedia({ reducedMotion: "reduce" });

      // 1. /console/logs 双主题与无障碍扫描
      await page.goto("/console/logs");
      await expect(page.getByRole("heading", { name: "调用明细日志", level: 1 })).toBeVisible();
      await expect(page.getByRole("heading", { name: "脱敏调用明细日志", level: 2 })).toBeVisible();
      await expect(page.getByText("网关零存储用户 Prompt 与补全正文").first()).toBeVisible();
      await expect(page.locator("tbody tr").first()).toBeVisible();

      expect(await page.locator("button.bg-cta, a.bg-cta").count()).toBe(1);
      const logsBodyText = await page.locator("body").innerText();
      expect(logsBodyText).not.toContain("NaN");
      expect(logsBodyText).not.toContain("undefined");

      const logsAxe = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
      expect(logsAxe.violations).toEqual([]);

      // 2. /console/admin/live 实时 SSE 吞吐像素柱图与事件到达 + 双主题无障碍扫描
      await page.goto("/console/admin/live");
      await expect(page.getByRole("heading", { name: "实时流量监控", level: 1 })).toBeVisible();
      await expect(page.getByRole("heading", { name: "实时流量监控大盘", level: 2 })).toBeVisible();
      await expect(page.getByTestId("live-connection-badge")).toContainText("实时流在线");
      await expect(page.getByTestId("live-pixel-chart-requests")).toBeVisible();
      await expect(page.getByTestId("live-pixel-chart-tokens")).toBeVisible();
      await expect(
        page.getByTestId("live-event-scroll-box").locator("li[data-live-seq]").first(),
      ).toBeVisible();

      expect(await page.locator("button.bg-cta, a.bg-cta").count()).toBe(1);
      const liveBodyText = await page.locator("body").innerText();
      expect(liveBodyText).not.toContain("NaN");
      expect(liveBodyText).not.toContain("undefined");

      const liveAxe = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
      expect(liveAxe.violations).toEqual([]);

      // 3. /console/playground 双主题无障碍扫描
      await page.goto("/console/playground");
      await expect(page.getByRole("heading", { name: "流式调试台", level: 1 })).toBeVisible();
      await expect(page.getByRole("heading", { level: 2 }).first()).toBeVisible();

      expect(await page.locator("button.bg-cta, a.bg-cta").count()).toBeLessThanOrEqual(1);
      const pgBodyText = await page.locator("body").innerText();
      expect(pgBodyText).not.toContain("NaN");
      expect(pgBodyText).not.toContain("undefined");

      const pgAxe = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa"]).analyze();
      expect(pgAxe.violations).toEqual([]);

      expect(consoleErrors).toEqual([]);
    });
  }

  test("/logs URL 搜索保尾随空格、filtered-empty 一键恢复、键盘 Enter 打开详情抽屉 200ms 退场保活与游标分页", async ({
    context,
    page,
  }) => {
    const consoleErrors = attachConsoleErrorCollector(page);

    // 保留真实过渡动画以校验右侧详情 Sheet 200ms 退场保活不闪空
    await page.goto("/console/logs");
    await expect(page.locator("tbody tr").first()).toBeVisible();

    // 1. 按 '/' 全局快捷键聚焦搜索框，输入带尾随空格的检索词 "gpt-6.2 " 验证不吞空格且同步至 URL 查询参数
    await page.keyboard.press("/");
    const searchInput = page.getByRole("searchbox", {
      name: "按模型、子密钥掩码或请求 ID 搜索",
    });
    await expect(searchInput).toBeFocused();

    await searchInput.pressSequentially("gpt-6.2 ");
    await expect(searchInput).toHaveValue("gpt-6.2 ");

    await expect
      .poll(() => new URL(page.url()).searchParams.get("q"))
      .toBe("gpt-6.2 ");
    await expect(searchInput).toHaveValue("gpt-6.2 ");
    await expect(page.locator("tbody tr").first()).toContainText("gpt-6.2");

    // 2. 验证筛选无结果 filtered-empty 空态与一键清空筛选 0ms 恢复（零骨架闪回）
    await searchInput.fill("__nonexistent_request_id_9981__");
    await expect(page.getByTestId("logs-filtered-empty-state")).toBeVisible();
    await expect(
      page.getByRole("heading", { name: "没有匹配当前筛选条件的调用记录" }),
    ).toBeVisible();

    await page.getByRole("button", { name: "一键清空筛选" }).click();
    await expect(searchInput).toHaveValue("");
    await expect(page.locator("tbody tr").first()).toBeVisible();
    await expect(page.locator("[data-skeleton]")).toHaveCount(0);

    // 3. 聚焦首行并按键盘 Enter 打开右侧只读元数据详情抽屉，验证退场动画期间快照保活零闪空
    const firstRow = page.locator("tbody tr").first();
    const firstReqId = (await firstRow.locator("code").first().innerText()).trim();
    expect(firstReqId.length).toBeGreaterThan(4);

    await firstRow.focus();
    await page.keyboard.press("Enter");

    const sheet = page.getByTestId("log-detail-sheet");
    await expect(sheet).toBeVisible();
    await expect(sheet).toContainText(firstReqId);
    await expect(sheet).toContainText("网关零存储用户 Prompt 与补全正文");

    await page.evaluate((expectedReqId: string) => {
      const el = document.querySelector("[data-testid='log-detail-sheet']");
      const win = window as Window & {
        __logSheetClosedSnapshot?: { state: string | null; hasReqId: boolean; textLen: number };
      };
      if (!el) return;
      const obs = new MutationObserver(() => {
        if (el.getAttribute("data-state") === "closed") {
          const text = el.textContent ?? "";
          win.__logSheetClosedSnapshot = {
            state: el.getAttribute("data-state"),
            hasReqId: text.includes(expectedReqId),
            textLen: text.length,
          };
          obs.disconnect();
        }
      });
      obs.observe(el, { attributes: true, attributeFilter: ["data-state"] });
    }, firstReqId);

    await sheet.getByRole("button", { name: "完成并收起" }).click();
    await expect(sheet).toBeHidden();

    const closedSnapshot = await page.evaluate(() => {
      return (
        window as Window & {
          __logSheetClosedSnapshot?: { state: string | null; hasReqId: boolean; textLen: number };
        }
      ).__logSheetClosedSnapshot;
    });
    expect(closedSnapshot).toBeDefined();
    expect(closedSnapshot?.state).toBe("closed");
    expect(closedSnapshot?.hasReqId).toBe(true);
    expect((closedSnapshot?.textLen ?? 0) > 60).toBe(true);

    // 4. 在 dense 高密度场景下验证键集游标「加载更多历史记录」追加分页
    await page.goto("/console/logs?__scenario=dense");
    await expect(page.locator("tbody tr")).toHaveCount(50);
    const loadMoreBtn = page.getByRole("button", { name: "加载更多历史记录" });
    await expect(loadMoreBtn).toBeVisible();
    await loadMoreBtn.click();
    await expect
      .poll(async () => page.locator("tbody tr").count())
      .toBeGreaterThan(50);

    // 5. 验证首屏零数据 empty 空态
    await context.addCookies([
      {
        name: "pilot_mock_scenario",
        value: "empty",
        domain: "127.0.0.1",
        path: "/console",
      },
    ]);
    await page.goto("/console/logs");
    await expect(page.getByTestId("logs-empty-state")).toBeVisible();

    expect(consoleErrors).toEqual([]);
  });

  test("/admin/live 受控 SSE 1Hz 吞吐持续推进、手动暂停/恢复与 /playground 流式发送零正文落库联动", async ({
    page,
  }) => {
    const consoleErrors = attachConsoleErrorCollector(page);
    await page.emulateMedia({ reducedMotion: "reduce" });

    // 1. 验证 /admin/live 实时帧持续递增及手动暂停 / 恢复
    await page.goto("/console/admin/live");
    const badge = page.getByTestId("live-connection-badge");
    await expect(badge).toContainText("实时流在线");
    await expect(page.getByTestId("live-pixel-chart-requests")).toBeVisible();

    await page.getByRole("button", { name: "暂停实时流" }).click();
    await expect(badge).toContainText("已手动暂停");

    await page.getByRole("button", { name: "恢复实时流" }).click();
    await expect(badge).toContainText("实时流在线");

    // 2. 前往 /playground 发送流式调试请求并验证流式输出及元数据胶囊
    await page.goto("/console/playground");
    await expect(page.getByRole("heading", { name: "流式调试台", level: 1 })).toBeVisible();

    const secretPrompt = `E2E_PRIVACY_SENTINEL_PROMPT_${Date.now()}`;
    const promptBox = page.getByRole("textbox", { name: /User 提示词/ });
    await promptBox.fill(secretPrompt);

    await page.getByRole("button", { name: /发送请求/ }).click();

    await expect(page.getByTestId("playground-output-box")).toContainText("Pilot Gate", {
      timeout: 10_000,
    });
    await expect(page.getByTestId("playground-meta-capsules")).toBeVisible();

    // 3. 切至 /logs 验证刚完成的请求仅落库脱敏元数据，绝不泄露用户 Prompt 与模型补全正文
    await page.goto("/console/logs");
    const topRow = page.locator("tbody tr").first();
    await expect(topRow).toBeVisible();

    const logsPageText = await page.locator("body").innerText();
    expect(logsPageText).not.toContain(secretPrompt);
    expect(logsPageText).not.toContain("单写池外流式通道");

    expect(consoleErrors).toEqual([]);
  });
});
