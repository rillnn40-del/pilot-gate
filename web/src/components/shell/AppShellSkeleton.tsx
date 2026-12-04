import { PageSkeleton } from "@/components/ui/skeleton";

/**
 * 首屏鉴权 checking 整壳同形骨架（L4 配方 1）：
 * - 统一标注 data-skeleton="" 供 Playwright 验证轮询期间零骨架闪回；
 * - 严格对齐真实 AppShell 尺寸（256px 桌面侧栏 + 56px 顶栏 + Bento 网格骨架）。
 */
export function AppShellSkeleton() {
  return (
    <div
      data-skeleton=""
      role="status"
      aria-label="正在加载控制台"
      className="flex min-h-dvh bg-background text-foreground"
    >
      <aside
        aria-hidden="true"
        className="hidden h-dvh w-64 shrink-0 flex-col gap-6 bg-card px-4 py-5 shadow-card md:flex"
      >
        <div className="flex items-center gap-3">
          <div className="skeleton-shimmer size-8 rounded-md" />
          <div className="flex flex-col gap-1.5">
            <div className="skeleton-shimmer h-4 w-28 rounded-sm" />
            <div className="skeleton-shimmer h-3 w-20 rounded-sm" />
          </div>
        </div>
        <div className="flex flex-col gap-1.5">
          {Array.from({ length: 5 }, (_, idx) => (
            <div key={idx} className="skeleton-shimmer h-10 w-full rounded-md" />
          ))}
        </div>
        <div className="mt-auto flex flex-col gap-3">
          <div className="skeleton-shimmer h-16 w-full rounded-lg" />
          <div className="skeleton-shimmer h-10 w-full rounded-md" />
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <div
          aria-hidden="true"
          className="flex h-14 items-center justify-between gap-3 px-4 sm:px-6 lg:px-8"
        >
          <div className="skeleton-shimmer h-5 w-40 rounded-md" />
          <div className="flex items-center gap-2">
            <div className="skeleton-shimmer h-8 w-24 rounded-md" />
            <div className="skeleton-shimmer h-8 w-28 rounded-md" />
          </div>
        </div>

        <div className="flex flex-1 flex-col gap-4 px-4 pt-2 pb-10 sm:px-6 lg:px-8">
          <PageSkeleton />
        </div>
      </div>
    </div>
  );
}
