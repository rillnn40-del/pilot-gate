import { describe, expect, it } from "vitest";

import { normalizeRouteSubpath, resolveRouteHeaderMeta } from "./navItems";
import { evaluateGlobalShortcut, OPEN_MODAL_SELECTOR } from "./useGlobalShortcuts";

describe("useGlobalShortcuts.ts — 焦点感知全局快捷键守卫纯函数测试", () => {
  it("Ctrl+K 与 Cmd+K 始终开关命令面板（含焦点在输入框或模态框已打开时），但带 Alt 或未登录时放行", () => {
    expect(
      evaluateGlobalShortcut(
        {
          key: "k",
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: true,
        },
        { enabled: true, hasOpenModal: true, role: "admin" },
      ),
    ).toEqual({ type: "toggle-command-palette" });

    expect(
      evaluateGlobalShortcut(
        {
          key: "K",
          ctrlKey: false,
          metaKey: true,
          altKey: false,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: false, role: "user" },
      ),
    ).toEqual({ type: "toggle-command-palette" });

    // 带 Alt 修饰键不误拦系统或编辑器快捷键
    expect(
      evaluateGlobalShortcut(
        {
          key: "k",
          ctrlKey: true,
          metaKey: false,
          altKey: true,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: false, role: "admin" },
      ),
    ).toEqual({ type: "none" });

    // 未登录态完全停用全局快捷键
    expect(
      evaluateGlobalShortcut(
        {
          key: "k",
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: false, hasOpenModal: false, role: "admin" },
      ),
    ).toEqual({ type: "none" });
  });

  it("焦点处于输入控件、模态浮层打开或中文 IME 合成期时，无修饰键 '/' 与数字键一律放行", () => {
    // 焦点在 INPUT / TEXTAREA / SELECT / contentEditable
    expect(
      evaluateGlobalShortcut(
        {
          key: "/",
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: true,
        },
        { enabled: true, hasOpenModal: false, role: "admin" },
      ),
    ).toEqual({ type: "none" });

    expect(
      evaluateGlobalShortcut(
        {
          key: "2",
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: true,
        },
        { enabled: true, hasOpenModal: false, role: "admin" },
      ),
    ).toEqual({ type: "none" });

    // 模态弹窗或警告确认框打开时放行
    expect(
      evaluateGlobalShortcut(
        {
          key: "1",
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: true, role: "admin" },
      ),
    ).toEqual({ type: "none" });

    // 中文输入法合成选词按数字键 1-8 绝不切页
    expect(
      evaluateGlobalShortcut(
        {
          key: "1",
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: true,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: false, role: "admin" },
      ),
    ).toEqual({ type: "none" });
  });

  it("空闲态 '/' 聚焦当前页搜索框，数字键 '1'–'8' 按角色 RBAC 映射一级路由", () => {
    expect(
      evaluateGlobalShortcut(
        {
          key: "/",
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: false, role: "user" },
      ),
    ).toEqual({ type: "focus-search" });

    // 管理员支持 1–8 全量跳转
    expect(
      evaluateGlobalShortcut(
        {
          key: "1",
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: false, role: "admin" },
      ),
    ).toEqual({ type: "navigate", to: "/overview", shortcut: "1" });

    expect(
      evaluateGlobalShortcut(
        {
          key: "5",
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: false, role: "admin" },
      ),
    ).toEqual({ type: "navigate", to: "/admin/channels", shortcut: "5" });

    expect(
      evaluateGlobalShortcut(
        {
          key: "8",
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: false, role: "admin" },
      ),
    ).toEqual({ type: "navigate", to: "/admin/live", shortcut: "8" });

    // 普通用户仅响应工作台 1–4，按 5–8 管理端数字键不越权跳转
    expect(
      evaluateGlobalShortcut(
        {
          key: "4",
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: false, role: "user" },
      ),
    ).toEqual({ type: "navigate", to: "/logs", shortcut: "4" });

    expect(
      evaluateGlobalShortcut(
        {
          key: "5",
          ctrlKey: false,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: false, role: "user" },
      ),
    ).toEqual({ type: "none" });
  });

  it("动态管理端基路径剥离、双斜杠容错折叠与顶栏路由眉标解析准确无误", () => {
    expect(normalizeRouteSubpath("/console/keys/", "/console")).toBe("/keys");
    expect(normalizeRouteSubpath("/console//keys", "/console")).toBe("/keys");
    expect(normalizeRouteSubpath("/console//", "/console")).toBe("/");
    expect(normalizeRouteSubpath("/gate/admin/pricing", "/gate")).toBe("/admin/pricing");
    expect(normalizeRouteSubpath("/console", "/console")).toBe("/");

    expect(resolveRouteHeaderMeta("/console/overview", "/console")).toEqual({
      eyebrow: "OVERVIEW & WALLET",
      title: "总览与钱包",
      groupLabel: "工作台",
    });
    expect(resolveRouteHeaderMeta("/console/admin/live", "/console")).toEqual({
      eyebrow: "LIVE TRAFFIC",
      title: "实时流量监控",
      groupLabel: "系统治理",
    });
  });

  it("W8: Ctrl+K 在 IME 合成期或锁定模态框打开时放行，普通模态框仍可开关，OPEN_MODAL_SELECTOR 覆盖下拉菜单", () => {
    expect(
      evaluateGlobalShortcut(
        {
          key: "k",
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          isComposing: true,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: false, role: "admin" },
      ),
    ).toEqual({ type: "none" });

    expect(
      evaluateGlobalShortcut(
        {
          key: "k",
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: true, hasLockedModal: true, role: "admin" },
      ),
    ).toEqual({ type: "none" });

    expect(
      evaluateGlobalShortcut(
        {
          key: "k",
          ctrlKey: true,
          metaKey: false,
          altKey: false,
          isComposing: false,
          targetEditable: false,
        },
        { enabled: true, hasOpenModal: true, hasLockedModal: false, role: "admin" },
      ),
    ).toEqual({ type: "toggle-command-palette" });

    expect(OPEN_MODAL_SELECTOR).toContain("[role='listbox']");
    expect(OPEN_MODAL_SELECTOR).toContain("[role='menu']");
  });
});
