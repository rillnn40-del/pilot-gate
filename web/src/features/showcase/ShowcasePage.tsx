import { Link } from "@tanstack/react-router";
import { ArrowLeftIcon, CommandIcon, LaptopIcon, MoonIcon, SunIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { LogoTile } from "@/components/motifs/Logo";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { formatShortcutKey } from "@/shared/format";
import { type ThemeMode, useTheme } from "@/shared/theme";

import { ControlsFormsSection } from "./ControlsFormsSection";
import { OverlaysSection } from "./OverlaysSection";
import { PaletteTypographySection } from "./PaletteTypographySection";
import { scrollToShowcaseSection, SHOWCASE_SECTIONS } from "./showcaseShared";
import { SkeletonMotifsSection } from "./SkeletonMotifsSection";

/**
 * Phase 0 八区标准陈列页主骨架（仅 import.meta.env.DEV 挂载，生产构建经死代码消除自动剔除）。
 * SHOWCASE_DEV_ONLY_SENTINEL
 */
export function ShowcasePage() {
  const { mode, setMode } = useTheme();
  const shortcutLabel = formatShortcutKey("K");
  const [commandOpen, setCommandOpen] = useState(false);

  // L1 全局快捷键守卫：Ctrl/Cmd + K 打开顶部 14% 锚定命令面板
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setCommandOpen((prev) => !prev);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  return (
    <div className="min-h-dvh bg-background text-foreground">
      {/* 吸顶顶栏：标志 + 8 区锚点 + 主题三态分段控件 + 命令面板触发器 */}
      <header className="sticky top-0 z-30 flex flex-wrap items-center justify-between gap-3 bg-background/85 px-4 py-3 backdrop-blur-md sm:px-6 lg:px-8">
        <div className="flex items-center gap-3">
          <LogoTile size={34} />
          <div className="flex flex-col">
            <div className="flex items-center gap-2">
              <span className="font-pixel text-pixel-lg tracking-[1px] text-foreground">PILOT GATE</span>
              <Badge variant="neutral" pixel>
                PHASE 0
              </Badge>
            </div>
            <span className="text-xs text-muted-foreground">
              落日暖纸像素风（Sunset Paper UI）组件基线陈列室
            </span>
          </div>
        </div>

        <nav aria-label="陈列室区块导航" className="hidden items-center gap-1 xl:flex">
          {SHOWCASE_SECTIONS.map((sec) => (
            <button
              key={sec.id}
              type="button"
              onClick={() => scrollToShowcaseSection(sec.id)}
              className="inline-flex h-8 items-center gap-1.5 rounded-md px-2.5 text-sm font-medium text-ink-2 transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            >
              <span className="font-pixel text-pixel text-muted-foreground">{sec.code}</span>
              <span>{sec.label}</span>
            </button>
          ))}
        </nav>

        <div className="flex flex-wrap items-center gap-2.5">
          <Button asChild variant="ghost" size="sm">
            <Link to="/overview">
              <ArrowLeftIcon className="size-3.5" />
              <span>返回工作台</span>
            </Link>
          </Button>

          <Button
            variant="outline"
            size="sm"
            aria-keyshortcuts="Control+K Meta+K"
            onClick={() => setCommandOpen(true)}
          >
            <CommandIcon className="size-3.5 text-muted-foreground" />
            <span>命令面板</span>
            <kbd aria-hidden="true" className="ml-1 font-pixel text-pixel text-muted-foreground">
              {shortcutLabel}
            </kbd>
          </Button>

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
              <span>系统</span>
            </ToggleGroupItem>
            <ToggleGroupItem value="light" aria-label="暖纸浅色主题">
              <SunIcon />
              <span>暖纸</span>
            </ToggleGroupItem>
            <ToggleGroupItem value="dark" aria-label="暖黑深色主题">
              <MoonIcon />
              <span>暖黑</span>
            </ToggleGroupItem>
          </ToggleGroup>
        </div>
      </header>

      <main
        id="main"
        className="mx-auto flex w-full max-w-7xl flex-col gap-12 px-4 pt-6 pb-16 sm:px-6 lg:px-8"
      >
        <PaletteTypographySection />
        <ControlsFormsSection />
        <OverlaysSection
          commandOpen={commandOpen}
          onCommandOpenChange={setCommandOpen}
          shortcutLabel={shortcutLabel}
          onSetThemeMode={setMode}
        />
        <SkeletonMotifsSection />
      </main>
    </div>
  );
}
