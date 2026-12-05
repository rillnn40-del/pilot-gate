import {
  BlocksIcon,
  CheckIcon,
  CopyIcon,
  LaptopIcon,
  LogOutIcon,
  MoonIcon,
  RefreshCwIcon,
  SunIcon,
  TimerIcon,
} from "lucide-react";
import { toast } from "sonner";

import {
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandShortcut,
} from "@/components/ui/command";
import { getAnthropicBaseUrl, getDataPlaneBaseUrl } from "@/shared/api";
import { copyText } from "@/shared/format";
import { POLL_INTERVAL_LABELS, type PollIntervalSec } from "@/shared/polling";
import { type ThemeMode, useTheme } from "@/shared/theme";
import type { UserRole } from "@/shared/types";

import { type ConsoleNavPath, getVisibleNavItems } from "./navItems";

export interface CommandPaletteProps {
  open: boolean;
  onOpenChange: (nextOpen: boolean) => void;
  role: UserRole;
  pollSec: PollIntervalSec;
  onPollSecChange: (next: PollIntervalSec) => void;
  onNavigate: (to: ConsoleNavPath | "/__showcase") => void;
  onRefreshAll: () => void;
  onLogout: () => void;
}

export function CommandPalette({
  open,
  onOpenChange,
  role,
  pollSec,
  onPollSecChange,
  onNavigate,
  onRefreshAll,
  onLogout,
}: CommandPaletteProps) {
  const { mode, setMode } = useTheme();
  const visibleNavItems = getVisibleNavItems(role);

  const runAndClose = (fn: () => void) => {
    onOpenChange(false);
    fn();
  };

  const handleCopyBaseUrl = async () => {
    const baseUrl = getDataPlaneBaseUrl();
    onOpenChange(false);
    const ok = await copyText(baseUrl);
    if (ok) {
      toast.success("已复制网关 /v1 Base URL", { description: baseUrl });
    } else {
      toast.error("复制失败，请手动复制网关地址", { description: baseUrl });
    }
  };

  const handleCopyAnthropicBaseUrl = async () => {
    const baseUrl = getAnthropicBaseUrl();
    onOpenChange(false);
    const ok = await copyText(baseUrl);
    if (ok) {
      toast.success("已复制 Claude / Anthropic Base URL（不含 /v1）", { description: baseUrl });
    } else {
      toast.error("复制失败，请手动复制 Claude 接入地址", { description: baseUrl });
    }
  };

  const applyThemeChoice = (nextMode: ThemeMode, label: string) => {
    runAndClose(() => {
      setMode(nextMode);
      toast.success(`已切换为「${label}」`);
    });
  };

  return (
    <CommandDialog
      open={open}
      onOpenChange={onOpenChange}
      title="控制台命令面板"
      description="搜索并跳转视图、切换主题或轮询间隔、复制网关地址"
    >
      <CommandInput placeholder="搜索视图、主题、轮询间隔或快捷指令…" />
      <CommandList>
        <CommandEmpty>没有找到匹配的视图或指令。</CommandEmpty>

        <CommandGroup heading="视图跳转">
          {visibleNavItems.map((item) => {
            const Icon = item.icon;
            return (
              <CommandItem
                key={item.to}
                value={`${item.label} ${item.eyebrow} ${item.to}`}
                onSelect={() => runAndClose(() => onNavigate(item.to))}
              >
                <Icon className="text-muted-foreground" />
                <span>{item.label}</span>
                <CommandShortcut>{item.shortcut}</CommandShortcut>
              </CommandItem>
            );
          })}

          {import.meta.env.DEV && (
            <CommandItem
              value="组件陈列室 Showcase Phase 0 /__showcase"
              onSelect={() => runAndClose(() => onNavigate("/__showcase"))}
            >
              <BlocksIcon className="text-muted-foreground" />
              <span>组件陈列室（Phase 0 基线）</span>
              <CommandShortcut>DEV</CommandShortcut>
            </CommandItem>
          )}
        </CommandGroup>

        <CommandGroup heading="快捷操作">
          <CommandItem
            value="复制网关 /v1 Base URL OpenAI Codex SDK endpoint"
            onSelect={() => void handleCopyBaseUrl()}
          >
            <CopyIcon className="text-muted-foreground" />
            <span>复制 OpenAI 兼容 /v1 Base URL</span>
          </CommandItem>
          <CommandItem
            value="复制 Claude Anthropic Base URL Claude Code /v1/messages endpoint"
            onSelect={() => void handleCopyAnthropicBaseUrl()}
          >
            <CopyIcon className="text-muted-foreground" />
            <span>复制 Claude / Anthropic Base URL（不含 /v1）</span>
          </CommandItem>
          <CommandItem
            value="立即同步当前数据 刷新缓存 Sync Refresh"
            onSelect={() =>
              runAndClose(() => {
                onRefreshAll();
                toast.info("已触发后台数据同步");
              })
            }
          >
            <RefreshCwIcon className="text-muted-foreground" />
            <span>立即同步当前数据</span>
          </CommandItem>
        </CommandGroup>

        <CommandGroup heading="界面主题">
          <CommandItem
            value="切换主题：跟随系统 Theme System"
            onSelect={() => applyThemeChoice("system", "跟随系统")}
          >
            <LaptopIcon className="text-muted-foreground" />
            <span>切换主题：跟随系统</span>
            {mode === "system" && <CheckIcon className="ml-auto text-brand" />}
          </CommandItem>
          <CommandItem
            value="切换主题：暖纸浅色 Theme Light Sunset Paper"
            onSelect={() => applyThemeChoice("light", "暖纸浅色")}
          >
            <SunIcon className="text-muted-foreground" />
            <span>切换主题：暖纸浅色</span>
            {mode === "light" && <CheckIcon className="ml-auto text-brand" />}
          </CommandItem>
          <CommandItem
            value="切换主题：暖黑深色 Theme Dark"
            onSelect={() => applyThemeChoice("dark", "暖黑深色")}
          >
            <MoonIcon className="text-muted-foreground" />
            <span>切换主题：暖黑深色</span>
            {mode === "dark" && <CheckIcon className="ml-auto text-brand" />}
          </CommandItem>
        </CommandGroup>

        <CommandGroup heading="自动刷新间隔">
          {POLL_INTERVAL_LABELS.map((opt) => (
            <CommandItem
              key={opt.value}
              value={`轮询间隔：${opt.label} 自动刷新 ${opt.value}s`}
              onSelect={() =>
                runAndClose(() => {
                  onPollSecChange(opt.value);
                  toast.success(`自动刷新已设为「${opt.shortLabel}」`);
                })
              }
            >
              <TimerIcon className="text-muted-foreground" />
              <span>轮询间隔：{opt.label}</span>
              {pollSec === opt.value && <CheckIcon className="ml-auto text-brand" />}
            </CommandItem>
          ))}
        </CommandGroup>

        <CommandGroup heading="会话管理">
          <CommandItem
            value="退出当前账号 退出登录 Sign out Logout"
            onSelect={() => runAndClose(onLogout)}
          >
            <LogOutIcon className="text-err" />
            <span className="text-err">退出当前账号</span>
          </CommandItem>
        </CommandGroup>
      </CommandList>
    </CommandDialog>
  );
}
