import { useEffect, useState } from "react";

import { cn } from "@/lib/utils";

export interface SkeletonProps extends React.ComponentProps<"div"> {
  shimmer?: boolean;
}

/**
 * 同形骨架占位块：统一标注 data-skeleton="" 供 Playwright 轮询零闪回检测。
 */
export function Skeleton({ className, shimmer = true, ...props }: SkeletonProps) {
  return (
    <div
      data-slot="skeleton"
      data-skeleton=""
      aria-hidden="true"
      className={cn("rounded-md bg-accent", shimmer && "skeleton-shimmer", className)}
      {...props}
    />
  );
}

export function PageSkeleton() {
  return (
    <div data-skeleton="" role="status" aria-label="正在加载" className="flex flex-col gap-4">
      <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-4">
        <div aria-hidden="true" className="skeleton-shimmer h-64 rounded-xl md:col-span-2 xl:row-span-2" />
        <div aria-hidden="true" className="skeleton-shimmer h-32 rounded-xl md:col-span-2" />
        <div aria-hidden="true" className="skeleton-shimmer h-28 rounded-xl" />
        <div aria-hidden="true" className="skeleton-shimmer h-28 rounded-xl" />
      </div>
      <span className="sr-only">正在加载…</span>
    </div>
  );
}

export function AppShellSkeleton() {
  return (
    <div data-skeleton="" role="status" aria-label="正在加载控制台" className="flex min-h-dvh">
      <aside className="hidden w-64 shrink-0 flex-col gap-4 bg-card px-4 py-5 shadow-card lg:flex">
        <div aria-hidden="true" className="skeleton-shimmer h-9 w-36 rounded-md" />
        {Array.from({ length: 5 }, (_, i) => (
          <div key={i} aria-hidden="true" className="skeleton-shimmer h-10 w-full rounded-md" />
        ))}
      </aside>
      <div className="flex min-w-0 flex-1 flex-col px-4 pt-4 pb-10 sm:px-6 lg:px-8">
        <div aria-hidden="true" className="skeleton-shimmer mb-4 h-10 w-full rounded-md" />
        <PageSkeleton />
      </div>
    </div>
  );
}

/**
 * 150ms 骨架延迟守卫（React 19 渲染期状态对齐重置，零 useEffect 同步 setState）。
 */
export function useDelayedFlag(flag: boolean, delayMs = 150): boolean {
  const [prevFlag, setPrevFlag] = useState(flag);
  const [elapsed, setElapsed] = useState(false);

  if (flag !== prevFlag) {
    setPrevFlag(flag);
    if (!flag && elapsed) setElapsed(false);
  }

  useEffect(() => {
    if (!flag) return;
    const timer = window.setTimeout(() => setElapsed(true), delayMs);
    return () => window.clearTimeout(timer);
  }, [flag, delayMs]);

  return flag && elapsed;
}
