import { useIsFetching } from "@tanstack/react-query";
import { CommandIcon, LaptopIcon, MenuIcon, MoonIcon, SunIcon } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { formatRelativeAge, formatShortcutKey } from "@/shared/format";
import {
  parsePollIntervalSec,
  POLL_INTERVAL_LABELS,
  type PollIntervalSec,
  useCoarseNowMs,
} from "@/shared/polling";
import { type ThemeMode, useTheme } from "@/shared/theme";

import { DevScenarioSelect } from "./DevScenarioSelect";
import { resolveRouteHeaderMeta } from "./navItems";

export interface TopBarProps {
  currentPathname: string;
  adminBasePath: string;
  lastServerNowMs: number | undefined;
  hasSyncError: boolean;
  pollSec: PollIntervalSec;
  onPollSecChange: (next: PollIntervalSec) => void;
  onOpenMobileNav: () => void;
  onOpenCommandPalette: () => void;
}

export function TopBar({
  currentPathname,
  adminBasePath,
  lastServerNowMs,
  hasSyncError,
  pollSec,
  onPollSecChange,
  onOpenMobileNav,
  onOpenCommandPalette,
}: TopBarProps) {
  const { mode, setMode } = useTheme();
  const isFetchingCount = useIsFetching({
    predicate: (q) => q.queryKey[0] !== "__mock",
  });
  const coarseNowMs = useCoarseNowMs();
  const shortcutLabel = formatShortcutKey("K");
  const routeMeta = resolveRouteHeaderMeta(currentPathname, adminBasePath);
  const isSyncing = isFetchingCount > 0;

  return (
    <header className="sticky top-0 z-30 flex min-h-14 flex-wrap items-center justify-between gap-3 bg-background/85 px-4 py-2 backdrop-blur-md sm:px-6 lg:px-8">
      <div className="flex min-w-0 items-center gap-2.5">
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="打开导航菜单"
          onClick={onOpenMobileNav}
          className="md:hidden"
        >
          <MenuIcon className="size-4" />
        </Button>

        <div className="flex min-w-0 items-baseline gap-2">
          <span className="eyebrow hidden sm:inline">{routeMeta.eyebrow}</span>
          <span aria-hidden="true" className="hidden text-xs text-muted-foreground sm:inline">
            /
          </span>
          <h1 className="truncate text-base font-semibold text-foreground">{routeMeta.title}</h1>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        {/* 后台同步状态点：6px 直角方点，仅 syncing 期间 bg-sun-3 animate-pulse */}
        <div
          role="status"
          aria-live="polite"
          className="hidden items-center gap-1.5 rounded-md bg-sunken px-2.5 py-1 text-xs text-ink-2 sm:inline-flex"
        >
          {isSyncing ? (
            <>
              <span aria-hidden="true" className="size-1.5 shrink-0 animate-pulse bg-sun-3" />
              <span>同步中</span>
            </>
          ) : hasSyncError ? (
            <>
              <span aria-hidden="true" className="size-1.5 shrink-0 bg-warn-dot" />
              <span className="text-warn">离线缓存</span>
            </>
          ) : (
            <>
              <span aria-hidden="true" className="size-1.5 shrink-0 bg-ok-dot" />
              <span className="tabular-nums">
                同步 · {formatRelativeAge(lastServerNowMs, coarseNowMs)}
              </span>
            </>
          )}
        </div>

        {/* 轮询间隔选择器 */}
        <Select
          value={String(pollSec)}
          onValueChange={(val) => onPollSecChange(parsePollIntervalSec(val))}
        >
          <SelectTrigger
            aria-label="自动刷新间隔"
            className="hidden h-8 w-28 px-2.5 text-xs lg:flex"
          >
            <SelectValue placeholder="刷新间隔" />
          </SelectTrigger>
          <SelectContent>
            {POLL_INTERVAL_LABELS.map((item) => (
              <SelectItem key={item.value} value={String(item.value)} className="text-xs">
                {item.shortLabel}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>

        {/* 开发态有状态 Mock 场景快切 */}
        {import.meta.env.DEV && <DevScenarioSelect />}

        {/* 三态主题切换 */}
        <ToggleGroup
          type="single"
          size="sm"
          aria-label="界面主题切换"
          value={mode}
          onValueChange={(val) => {
            if (val === "system" || val === "light" || val === "dark") {
              setMode(val as ThemeMode);
            }
          }}
        >
          <ToggleGroupItem value="system" aria-label="跟随系统主题">
            <LaptopIcon />
            <span className="hidden md:inline">系统</span>
          </ToggleGroupItem>
          <ToggleGroupItem value="light" aria-label="暖纸浅色主题">
            <SunIcon />
            <span className="hidden md:inline">暖纸</span>
          </ToggleGroupItem>
          <ToggleGroupItem value="dark" aria-label="暖黑深色主题">
            <MoonIcon />
            <span className="hidden md:inline">暖黑</span>
          </ToggleGroupItem>
        </ToggleGroup>

        {/* ⌘K / Ctrl K 命令面板触发器 */}
        <Button
          variant="outline"
          size="sm"
          aria-label={`打开命令面板 (${shortcutLabel})`}
          aria-keyshortcuts="Control+K Meta+K"
          onClick={onOpenCommandPalette}
        >
          <CommandIcon className="size-3.5 text-muted-foreground" />
          <span className="hidden sm:inline">命令面板</span>
          <kbd
            aria-hidden="true"
            className="font-pixel text-pixel tracking-[1px] text-muted-foreground"
          >
            {shortcutLabel}
          </kbd>
        </Button>
      </div>
    </header>
  );
}
