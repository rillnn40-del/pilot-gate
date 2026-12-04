import { useEffect } from "react";

import type { UserRole } from "@/shared/types";

import { type ConsoleNavPath, getVisibleNavItems } from "./navItems";

const EDITABLE_TAG_NAMES = new Set(["INPUT", "TEXTAREA", "SELECT"]);

export const OPEN_MODAL_SELECTOR =
  ":is([role='dialog'], [role='alertdialog'], [role='listbox'], [role='menu'], [role='combobox'][aria-expanded='true']):not([data-state='closed']):not([data-closed]):not([hidden]):not(dialog:not([open])), dialog[open]";

export const LOCKED_MODAL_SELECTOR =
  ":is([role='alertdialog'], [role='dialog'][data-lock-close='true']):not([data-state='closed']):not([data-closed]):not([hidden])";

export interface ShortcutEventSnapshot {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  isComposing: boolean;
  targetEditable: boolean;
}

export interface ShortcutGuardState {
  enabled: boolean;
  hasOpenModal: boolean;
  hasLockedModal?: boolean;
  role: UserRole;
}

export type GlobalShortcutDecision =
  | { type: "none" }
  | { type: "toggle-command-palette" }
  | { type: "focus-search" }
  | { type: "navigate"; to: ConsoleNavPath; shortcut: string };

/**
 * 零 DOM 耦合的全局快捷键纯决策函数（L1 fluid-console-architecture 第 5 节硬契约）：
 * 1. Ctrl/Cmd + K（无 Alt）始终触发开关命令面板；
 * 2. 其它含修饰键或处于中文 IME 合成期（isComposing）的按键一律放行；
 * 3. 无修饰键时，若焦点在输入控件（INPUT/TEXTAREA/SELECT/contentEditable）或存在任何打开态模态浮层，一律放行；
 * 4. '/' 聚焦当前页 [data-search-input] 搜索框；
 * 5. 数字键 '1'–'8' 零延迟切换当前角色可见的一级导航视图（普通用户忽略 5–8 管理端视图）。
 */
export function evaluateGlobalShortcut(
  event: ShortcutEventSnapshot,
  guard: ShortcutGuardState,
): GlobalShortcutDecision {
  if (!guard.enabled) {
    return { type: "none" };
  }

  if ((event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === "k") {
    if (event.isComposing || guard.hasLockedModal) {
      return { type: "none" };
    }
    return { type: "toggle-command-palette" };
  }

  if (event.ctrlKey || event.metaKey || event.altKey || event.isComposing) {
    return { type: "none" };
  }

  if (event.targetEditable || guard.hasOpenModal) {
    return { type: "none" };
  }

  if (event.key === "/") {
    return { type: "focus-search" };
  }

  if (/^[1-8]$/.test(event.key)) {
    const visibleItems = getVisibleNavItems(guard.role);
    const targetItem = visibleItems.find((item) => item.shortcut === event.key);
    if (targetItem) {
      return { type: "navigate", to: targetItem.to, shortcut: targetItem.shortcut };
    }
  }

  return { type: "none" };
}

export function isEditableEventTarget(target: EventTarget | null): boolean {
  if (!target || typeof HTMLElement === "undefined" || !(target instanceof HTMLElement)) {
    return false;
  }
  if (EDITABLE_TAG_NAMES.has(target.tagName)) {
    return true;
  }
  if (target.isContentEditable || target.getAttribute("contenteditable") === "true") {
    return true;
  }
  return Boolean(target.closest("[contenteditable='true']"));
}

export function hasAnyOpenModal(doc: Document | undefined = typeof document !== "undefined" ? document : undefined): boolean {
  if (!doc) return false;
  return Boolean(doc.querySelector(OPEN_MODAL_SELECTOR));
}

export function hasAnyLockedModal(doc: Document | undefined = typeof document !== "undefined" ? document : undefined): boolean {
  if (!doc) return false;
  return Boolean(doc.querySelector(LOCKED_MODAL_SELECTOR));
}

export function focusCurrentPageSearchInput(
  doc: Document | undefined = typeof document !== "undefined" ? document : undefined,
): boolean {
  if (!doc) return false;
  const candidate = doc.querySelector<HTMLInputElement>(
    "input[data-search-input]:not(:disabled), [data-search-input] input:not(:disabled)",
  );
  if (!candidate) return false;
  candidate.focus();
  candidate.select?.();
  return true;
}

export interface UseGlobalShortcutsOptions {
  enabled: boolean;
  role: UserRole;
  onToggleCommandPalette: () => void;
  onNavigate: (to: ConsoleNavPath) => void;
}

export function useGlobalShortcuts({
  enabled,
  role,
  onToggleCommandPalette,
  onNavigate,
}: UseGlobalShortcutsOptions): void {
  useEffect(() => {
    if (!enabled) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      const decision = evaluateGlobalShortcut(
        {
          key: e.key,
          ctrlKey: e.ctrlKey,
          metaKey: e.metaKey,
          altKey: e.altKey,
          isComposing: e.isComposing,
          targetEditable: isEditableEventTarget(e.target),
        },
        {
          enabled,
          hasOpenModal: hasAnyOpenModal(),
          hasLockedModal: hasAnyLockedModal(),
          role,
        },
      );

      if (decision.type === "none") {
        return;
      }

      if (decision.type === "toggle-command-palette") {
        e.preventDefault();
        onToggleCommandPalette();
        return;
      }

      if (decision.type === "focus-search") {
        if (focusCurrentPageSearchInput()) {
          e.preventDefault();
        }
        return;
      }

      if (decision.type === "navigate") {
        e.preventDefault();
        onNavigate(decision.to);
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [enabled, role, onToggleCommandPalette, onNavigate]);
}
