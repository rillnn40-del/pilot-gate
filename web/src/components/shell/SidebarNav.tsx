import { Link } from "@tanstack/react-router";
import { BlocksIcon, KeyRoundIcon, LogOutIcon } from "lucide-react";

import { LogoTile } from "@/components/motifs/Logo";
import { Avatar } from "@/components/ui/avatar";
import { Badge } from "@/components/ui/badge";
import { IconAction } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { formatBrandWordmark, formatNanoUsd, resolveSiteName } from "@/shared/format";
import type { BootstrapSummaryDto, SessionDto } from "@/shared/types";

import { getVisibleNavItems, normalizeRouteSubpath, type PrimaryNavItem } from "./navItems";

export interface SidebarNavProps {
  session: SessionDto;
  summary: BootstrapSummaryDto;
  currentPathname: string;
  adminBasePath: string;
  isLoggingOut: boolean;
  onLogout: () => void;
  onOpenChangePassword?: () => void;
  /** 移动端抽屉内点击导航后自动收起抽屉。 */
  onNavigate?: () => void;
  /**
   * 全屏唯一呼吸点门控（L3 05_motion_profile.md）：
   * 桌面常驻侧栏传 true，窄屏 Sheet 副本传 false，确保 DOM 中至多 1 处 animate-ping。
   */
  allowPing?: boolean;
  className?: string;
}

function ActivePixelMark() {
  return (
    <span
      aria-hidden="true"
      className="absolute top-1/2 left-1 flex -translate-y-1/2 flex-col gap-[2px]"
    >
      <span className="size-1 bg-sun-1" />
      <span className="size-1 bg-sun-3" />
      <span className="size-1 bg-sun-5" />
    </span>
  );
}

function NavGroupSection({
  eyebrow,
  title,
  items,
  currentSubpath,
  onNavigate,
}: {
  eyebrow: string;
  title: string;
  items: PrimaryNavItem[];
  currentSubpath: string;
  onNavigate?: (() => void) | undefined;
}) {
  if (items.length === 0) return null;

  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between px-2.5">
        <span className="eyebrow">{eyebrow}</span>
        <span className="text-xs text-muted-foreground">{title}</span>
      </div>
      <ul className="flex flex-col gap-0.5">
        {items.map((item) => {
          const Icon = item.icon;
          const isActive =
            currentSubpath === item.to ||
            currentSubpath.startsWith(`${item.to}/`) ||
            (item.to === "/overview" && currentSubpath === "/");

          return (
            <li key={item.to}>
              <Link
                to={item.to}
                onClick={onNavigate}
                aria-current={isActive ? "page" : undefined}
                className={cn(
                  "relative flex h-10 items-center gap-2.5 rounded-md pr-2.5 pl-3.5 text-sm font-medium transition-colors duration-150 outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring",
                  isActive
                    ? "bg-accent text-foreground"
                    : "text-ink-2 hover:bg-accent/60 hover:text-foreground",
                )}
              >
                {isActive && <ActivePixelMark />}
                <Icon
                  aria-hidden="true"
                  className={cn(
                    "size-4 shrink-0",
                    isActive ? "text-brand" : "text-muted-foreground",
                  )}
                />
                <span className="min-w-0 flex-1 truncate">{item.label}</span>
                <kbd
                  aria-hidden="true"
                  className="font-pixel text-pixel tracking-[1px] text-muted-foreground"
                >
                  {item.shortcut}
                </kbd>
              </Link>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

export function SidebarNav({
  session,
  summary,
  currentPathname,
  adminBasePath,
  isLoggingOut,
  onLogout,
  onOpenChangePassword,
  onNavigate,
  allowPing = true,
  className,
}: SidebarNavProps) {
  const currentSubpath = normalizeRouteSubpath(currentPathname, adminBasePath);
  const visibleItems = getVisibleNavItems(session.role);
  const workbenchItems = visibleItems.filter((item) => item.group === "workbench");
  const governanceItems = visibleItems.filter((item) => item.group === "governance");
  const isHealthy = summary.healthyChannelsCount > 0;
  const isShowcaseActive = currentSubpath === "/__showcase";

  return (
    <div className={cn("flex h-full flex-col gap-6 px-4 py-5", className)}>
      {/* 品牌头部 */}
      <div className="flex items-center gap-3 px-1">
        <LogoTile size={34} />
        <div className="flex min-w-0 flex-col">
          <span className="truncate font-pixel text-pixel-lg tracking-[1px] text-foreground">
            {formatBrandWordmark(resolveSiteName())}
          </span>
          <span className="truncate text-xs text-muted-foreground">
            多协议 LLM 网关
          </span>
        </div>
      </div>

      {/* 主导航分组 */}
      <nav aria-label="控制台主导航" className="flex flex-col gap-5">
        <NavGroupSection
          eyebrow="WORKBENCH"
          title="工作台"
          items={workbenchItems}
          currentSubpath={currentSubpath}
          onNavigate={onNavigate}
        />

        {governanceItems.length > 0 && (
          <NavGroupSection
            eyebrow="GOVERNANCE"
            title="系统治理"
            items={governanceItems}
            currentSubpath={currentSubpath}
            onNavigate={onNavigate}
          />
        )}

        {import.meta.env.DEV && (
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center justify-between px-2.5">
              <span className="eyebrow">DEV BASELINE</span>
              <span className="text-xs text-muted-foreground">开发基线</span>
            </div>
            <Link
              to="/__showcase"
              onClick={onNavigate}
              aria-current={isShowcaseActive ? "page" : undefined}
              className={cn(
                "relative flex h-10 items-center gap-2.5 rounded-md pr-2.5 pl-3.5 text-sm font-medium transition-colors duration-150 outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring",
                isShowcaseActive
                  ? "bg-accent text-foreground"
                  : "text-ink-2 hover:bg-accent/60 hover:text-foreground",
              )}
            >
              {isShowcaseActive && <ActivePixelMark />}
              <BlocksIcon
                aria-hidden="true"
                className={cn(
                  "size-4 shrink-0",
                  isShowcaseActive ? "text-brand" : "text-muted-foreground",
                )}
              />
              <span className="min-w-0 flex-1 truncate">组件陈列室</span>
              <Badge variant="neutral" pixel>
                DEV
              </Badge>
            </Link>
          </div>
        )}
      </nav>

      {/* 底部服务健康状态凹面卡 + 当前账户栏 */}
      <div className="mt-auto flex flex-col gap-3">
        <div className="flex flex-col gap-2 rounded-lg bg-sunken p-3.5 text-xs">
          <div className="flex items-center justify-between gap-2">
            <div className="flex min-w-0 items-center gap-2">
              {isHealthy ? (
                <span aria-hidden="true" className="relative inline-flex size-2 shrink-0">
                  {allowPing && (
                    <span className="absolute inset-0 animate-ping bg-ok-dot opacity-60" />
                  )}
                  <span className="relative size-2 bg-ok-dot" />
                </span>
              ) : (
                <span aria-hidden="true" className="inline-flex size-2 shrink-0 bg-warn-dot" />
              )}
              <span className={cn("truncate font-medium", isHealthy ? "text-foreground" : "text-warn")}>
                {isHealthy
                  ? `服务就绪 · ${summary.healthyChannelsCount} 活跃渠道`
                  : "暂无可用上游渠道"}
              </span>
            </div>
          </div>

          <div className="flex items-center justify-between gap-2 text-muted-foreground">
            <span>钱包余额</span>
            <span className="font-mono font-medium tabular-nums text-foreground">
              {formatNanoUsd(summary.balanceNanoUsd)}
            </span>
          </div>
        </div>

        <div className="flex items-center gap-2.5 px-1 pt-0.5">
          <Avatar name={session.displayName} seed={session.userId} size={32} />
          <div className="flex min-w-0 flex-1 flex-col">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-sm font-medium text-foreground">
                {session.displayName}
              </span>
              <Badge variant={session.role === "admin" ? "solid" : "neutral"} pixel>
                {session.role === "admin" ? "ADMIN" : "USER"}
              </Badge>
            </div>
            <span className="truncate text-xs text-muted-foreground">{session.email}</span>
          </div>
          <div className="flex shrink-0 items-center gap-0.5">
            {onOpenChangePassword && (
              <IconAction
                label="修改登录密码"
                reasonWhenDisabled="正在退出当前会话"
                disabled={isLoggingOut}
                onClick={onOpenChangePassword}
              >
                <KeyRoundIcon className="size-4" />
              </IconAction>
            )}
            <IconAction
              label="退出登录"
              reasonWhenDisabled="正在退出当前会话"
              disabled={isLoggingOut}
              onClick={onLogout}
            >
              <LogOutIcon className="size-4" />
            </IconAction>
          </div>
        </div>
      </div>
    </div>
  );
}
