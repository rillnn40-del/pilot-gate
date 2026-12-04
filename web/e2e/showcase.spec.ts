import fs from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const SCREENSHOT_DIR = path.resolve(__dirname, "../test-results");

test.describe("Phase 0 Showcase — 双主题、零外部请求、浮层交互、截图留档与 Axe 无障碍门禁", () => {
  test.beforeAll(async () => {
    await fs.mkdir(SCREENSHOT_DIR, { recursive: true });
  });

  for (const theme of ["light", "dark"] as const) {
    test(`[${theme}] /console/ 引导卡与 /console/__showcase 8 区陈列页零报错渲染、截图留档且通过 WCAG AA`, async ({
      page,
    }) => {
      const consoleErrors: string[] = [];
      const externalRequests: string[] = [];

      page.on("console", (msg) => {
        if (msg.type() === "error") {
          consoleErrors.push(msg.text());
        }
      });
      page.on("pageerror", (err) => {
        consoleErrors.push(err.message);
      });
      page.on("request", (req) => {
        const url = req.url();
        if (!url.startsWith("http://127.0.0.1:4173") && !url.startsWith("data:") && !url.startsWith("blob:")) {
          externalRequests.push(url);
        }
      });

      await page.addInitScript((initialTheme: "light" | "dark") => {
        window.localStorage.setItem("app_theme", initialTheme);
      }, theme);

      // 开启减少动态效果以获取终态清晰截图与确定性对比度检测
      await page.emulateMedia({ reducedMotion: "reduce" });

      // 1. 访问根入口 /console/，验证重定向至常驻壳层 /console/overview、Mock bootstrap 连通且可点击进入 /__showcase
      await page.goto("/console/");
      await expect(page).toHaveURL(/\/console\/overview$/);
      await expect(page.getByRole("heading", { name: "当前账户实时可用余额" })).toBeVisible();
      await expect(page.getByText(/服务就绪 · \d+ 活跃渠道/)).toBeVisible();

      // 验证首帧类名与 color-scheme 同步
      const rootScheme = await page.evaluate(() => ({
        isDark: document.documentElement.classList.contains("dark"),
        colorScheme: document.documentElement.style.colorScheme,
      }));
      expect(rootScheme.isDark).toBe(theme === "dark");
      expect(rootScheme.colorScheme).toBe(theme);

      // 2. 零刷新客户端路由跳转至 /console/__showcase
      await page.getByRole("link", { name: /进入 8 区组件陈列室/ }).click();
      await expect(page).toHaveURL(/\/console\/__showcase$/);

      // 核验全部 8 个标准区块标题可见且全页无异常占位串
      for (const heading of [
        "色板与状态",
        "字阶与字重",
        "按钮全矩阵",
        "徽标与 5 色令牌头像",
        "表单控件与 L2 低阻力输入工艺",
        "浮层触发器",
        "同形骨架屏",
        "品牌母题与纯 SVG 像素数据件",
      ]) {
        await expect(page.getByRole("heading", { name: heading })).toBeVisible();
      }

      const bodyText = await page.locator("body").innerText();
      expect(bodyText).not.toContain("NaN");
      expect(bodyText).not.toContain("undefined");

      // 保存双主题全页目检截图留档
      await page.screenshot({
        path: path.join(SCREENSHOT_DIR, `showcase-${theme}.png`),
        fullPage: true,
      });

      // 3. 逐一验证 Dialog、危险 AlertDialog、右侧 Sheet、顶部 14% CommandDialog 打开与关闭并留存浮层截图
      await page.getByRole("button", { name: /打开常规弹窗/ }).click();
      await expect(page.getByRole("dialog", { name: "调整虚拟子 Key 配额上限" })).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(page.getByRole("dialog", { name: "调整虚拟子 Key 配额上限" })).toBeHidden();

      await page.getByRole("button", { name: /打开危险确认框/ }).click();
      await expect(page.getByRole("alertdialog", { name: "确认吊销虚拟子 Key？" })).toBeVisible();
      if (theme === "light") {
        await page.screenshot({
          path: path.join(SCREENSHOT_DIR, "showcase-alert-light.png"),
        });
      }
      await page.getByRole("button", { name: "取消" }).click();
      await expect(page.getByRole("alertdialog", { name: "确认吊销虚拟子 Key？" })).toBeHidden();

      await page.getByRole("button", { name: /打开右侧详情抽屉/ }).click();
      await expect(page.getByRole("dialog", { name: "req_01j9x8k018" })).toBeVisible();
      await page.getByRole("button", { name: "关闭详情" }).click();
      await expect(page.getByRole("dialog", { name: "req_01j9x8k018" })).toBeHidden();

      await page.getByRole("button", { name: /打开 14% 顶锚命令面板/ }).click();
      await expect(page.getByPlaceholder("跳转陈列区块或执行快捷动作…")).toBeVisible();
      if (theme === "dark") {
        await page.screenshot({
          path: path.join(SCREENSHOT_DIR, "showcase-command-dark.png"),
        });
      }
      await page.keyboard.press("Escape");
      await expect(page.getByPlaceholder("跳转陈列区块或执行快捷动作…")).toBeHidden();

      // 4. 运行 Axe WCAG 2.1 AA 自动化审计
      const axeResults = await new AxeBuilder({ page })
        .withTags(["wcag2a", "wcag2aa"])
        .analyze();
      expect(axeResults.violations).toEqual([]);

      expect(consoleErrors).toEqual([]);
      expect(externalRequests).toEqual([]);
    });
  }
});
