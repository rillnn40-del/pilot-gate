import {
  ActivityIcon,
  CoinsIcon,
  KeyRoundIcon,
  LayoutDashboardIcon,
  type LucideIcon,
  NetworkIcon,
  ScrollTextIcon,
  TerminalIcon,
  UsersIcon,
} from "lucide-react";

import type { UserRole } from "@/shared/types";

export type ConsoleNavPath =
  | "/overview"
  | "/keys"
  | "/playground"
  | "/logs"
  | "/admin/channels"
  | "/admin/pricing"
  | "/admin/tenants"
  | "/admin/live";

export type NavGroupKey = "workbench" | "governance";

export interface PrimaryNavItem {
  shortcut: "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8";
  to: ConsoleNavPath;
  label: string;
  eyebrow: string;
  group: NavGroupKey;
  adminOnly: boolean;
  icon: LucideIcon;
}

export const PRIMARY_NAV_ITEMS: ReadonlyArray<PrimaryNavItem> = [
  {
    shortcut: "1",
    to: "/overview",
    label: "总览与钱包",
    eyebrow: "OVERVIEW & WALLET",
    group: "workbench",
    adminOnly: false,
    icon: LayoutDashboardIcon,
  },
  {
    shortcut: "2",
    to: "/keys",
    label: "我的 API Keys",
    eyebrow: "VIRTUAL KEYS",
    group: "workbench",
    adminOnly: false,
    icon: KeyRoundIcon,
  },
  {
    shortcut: "3",
    to: "/playground",
    label: "流式调试台",
    eyebrow: "STREAM PLAYGROUND",
    group: "workbench",
    adminOnly: false,
    icon: TerminalIcon,
  },
  {
    shortcut: "4",
    to: "/logs",
    label: "调用明细日志",
    eyebrow: "USAGE LOGS",
    group: "workbench",
    adminOnly: false,
    icon: ScrollTextIcon,
  },
  {
    shortcut: "5",
    to: "/admin/channels",
    label: "上游渠道与号池",
    eyebrow: "UPSTREAM CHANNELS",
    group: "governance",
    adminOnly: true,
    icon: NetworkIcon,
  },
  {
    shortcut: "6",
    to: "/admin/pricing",
    label: "模型定价目录",
    eyebrow: "MODEL PRICING",
    group: "governance",
    adminOnly: true,
    icon: CoinsIcon,
  },
  {
    shortcut: "7",
    to: "/admin/tenants",
    label: "租户与券码治理",
    eyebrow: "TENANTS & CODES",
    group: "governance",
    adminOnly: true,
    icon: UsersIcon,
  },
  {
    shortcut: "8",
    to: "/admin/live",
    label: "实时流量监控",
    eyebrow: "LIVE TRAFFIC",
    group: "governance",
    adminOnly: true,
    icon: ActivityIcon,
  },
];

export function getVisibleNavItems(role: UserRole): PrimaryNavItem[] {
  return PRIMARY_NAV_ITEMS.filter((item) => !item.adminOnly || role === "admin");
}

export interface RouteHeaderMeta {
  eyebrow: string;
  title: string;
  groupLabel: string;
}

export function normalizeRouteSubpath(pathname: string, adminBasePath = "/console"): string {
  const cleanBase = adminBasePath.replace(/\/{2,}/g, "/").replace(/\/+$/, "");
  let sub = pathname.replace(/\/{2,}/g, "/");
  if (cleanBase && (sub === cleanBase || sub.startsWith(`${cleanBase}/`))) {
    sub = sub.slice(cleanBase.length) || "/";
  }
  const trimmed = sub.replace(/\/+$/, "");
  return trimmed.length > 0 ? trimmed : "/";
}

export function resolveRouteHeaderMeta(
  pathname: string,
  adminBasePath = "/console",
): RouteHeaderMeta {
  const sub = normalizeRouteSubpath(pathname, adminBasePath);
  if (sub === "/" || sub === "/overview") {
    return { eyebrow: "OVERVIEW & WALLET", title: "总览与钱包", groupLabel: "工作台" };
  }
  const matched = PRIMARY_NAV_ITEMS.find(
    (item) => sub === item.to || sub.startsWith(`${item.to}/`),
  );
  if (matched) {
    return {
      eyebrow: matched.eyebrow,
      title: matched.label,
      groupLabel: matched.group === "governance" ? "系统治理" : "工作台",
    };
  }
  if (import.meta.env.DEV && sub === "/__showcase") {
    return { eyebrow: "PHASE 0 BASELINE", title: "组件陈列室", groupLabel: "开发基线" };
  }
  return { eyebrow: "CONSOLE", title: "控制台", groupLabel: "工作台" };
}
