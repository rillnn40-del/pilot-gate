import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Outlet, useLocation, useRouter } from "@tanstack/react-router";
import { RefreshCwIcon, RotateCcwIcon, TriangleAlertIcon, WifiOffIcon } from "lucide-react";
import { type ReactNode, useCallback, useEffect, useState } from "react";
import { toast } from "sonner";

import { LogoTile } from "@/components/motifs/Logo";
import { Button } from "@/components/ui/button";
import { Panel } from "@/components/ui/panel";
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import {
  ApiClientError,
  isSessionExpiredError,
  logoutSession,
  notifySessionCleared,
  registerSessionExpiredHandler,
  setSessionCsrfToken,
  switchMockScenario,
} from "@/shared/api";
import {
  formatBrandWordmark,
  recordServerNowMs,
  resolveAdminBasePath,
  resolveSiteName,
} from "@/shared/format";
import { usePollInterval } from "@/shared/polling";
import { bootstrapQueryOptions, queryKeys } from "@/shared/queryKeys";
import type { BootstrapResponse } from "@/shared/types";

import { AppShellSkeleton } from "./AppShellSkeleton";
import { ChangePasswordDialog } from "./ChangePasswordDialog";
import { CommandPalette } from "./CommandPalette";
import { type ConsoleNavPath, normalizeRouteSubpath } from "./navItems";
import { SidebarNav } from "./SidebarNav";
import { TopBar } from "./TopBar";
import { useGlobalShortcuts } from "./useGlobalShortcuts";

export interface AppShellProps {
  renderAuthPage: (onAuthenticated: (boot: BootstrapResponse) => void) => ReactNode;
}

function AppOfflineScreen({
  error,
  isRetrying,
  onRetry,
}: {
  error: unknown;
  isRetrying: boolean;
  onRetry: () => void;
}) {
  const [restoringMock, setRestoringMock] = useState(false);
  const message =
    error instanceof ApiClientError
      ? `${error.message} (${error.code})`
      : "网络连接异常或网关管控面尚未就绪，请检查服务运行状态后重试。";

  const handleRestoreDefaultMock = async () => {
    setRestoringMock(true);
    try {
      await switchMockScenario("default");
      onRetry();
    } catch {
      toast.error("恢复默认 Mock 场景失败");
    } finally {
      setRestoringMock(false);
    }
  };

  return (
    <div className="flex min-h-dvh flex-col items-center justify-center bg-background px-4 py-12 text-foreground">
      <div className="mb-6 flex items-center gap-2.5">
        <LogoTile size={32} />
        <span className="font-pixel text-pixel-lg tracking-[1px]">
          {formatBrandWordmark(resolveSiteName())}
        </span>
      </div>

      <main id="main" className="w-full max-w-md">
        <Panel
          eyebrow="CONNECTION OFFLINE"
          title="暂时无法连接管控面"
          description="首次状态同步未成功，重试后将自动进入控制台。"
          bodyClassName="gap-5"
        >
          <div
            role="alert"
            className="flex items-start gap-2.5 rounded-lg bg-sunken p-3.5 text-xs text-ink-2"
          >
            <WifiOffIcon className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden="true" />
            <span className="min-w-0 break-words">{message}</span>
          </div>

          <div className="flex flex-wrap items-center justify-end gap-2 border-t pt-4">
            {import.meta.env.DEV && (
              <Button
                variant="outline"
                size="sm"
                loading={restoringMock}
                onClick={() => void handleRestoreDefaultMock()}
              >
                <RotateCcwIcon className="size-3.5" />
                <span>恢复默认 Mock</span>
              </Button>
            )}
            <Button variant="cta" size="sm" loading={isRetrying} onClick={onRetry}>
              <RefreshCwIcon className="size-3.5" />
              <span>{isRetrying ? "正在重连…" : "立即重试"}</span>
            </Button>
          </div>
        </Panel>
      </main>
    </div>
  );
}

export function AppShell({ renderAuthPage }: AppShellProps) {
  const queryClient = useQueryClient();
  const router = useRouter();
  const location = useLocation();
  const adminBasePath = resolveAdminBasePath();
  const { pollSec, setPollSec } = usePollInterval();

  const [signedOutLatched, setSignedOutLatched] = useState(false);
  const [sessionEpoch, setSessionEpoch] = useState(0);
  const [commandOpen, setCommandOpen] = useState(false);
  const [mobileNavOpen, setMobileNavOpen] = useState(false);
  const [changePasswordOpen, setChangePasswordOpen] = useState(false);
  const [changePasswordNonce, setChangePasswordNonce] = useState(0);
  const [isLoggingOut, setIsLoggingOut] = useState(false);

  const bootstrapQuery = useQuery({
    ...bootstrapQueryOptions(pollSec),
    enabled: !signedOutLatched,
  });

  /**
   * 鉴权态集中收场（L1 fluid-console-architecture 第 2 节硬契约）：
   * 一次性关闭全部全局浮层、中止并清空共享缓存、递增会话代际卸载子视图残余浮层、切回登录视图。
   */
  const teardownToAuth = useCallback(() => {
    setSignedOutLatched(true);
    setCommandOpen(false);
    setMobileNavOpen(false);
    setChangePasswordOpen(false);
    setSessionEpoch((e) => e + 1);
    setSessionCsrfToken(null);
    notifySessionCleared();
    queryClient.clear();
  }, [
    queryClient,
    setSignedOutLatched,
    setCommandOpen,
    setMobileNavOpen,
    setChangePasswordOpen,
    setSessionEpoch,
  ]);

  useEffect(() => {
    return registerSessionExpiredHandler(() => {
      teardownToAuth();
    });
  }, [teardownToAuth]);

  const handleAuthenticated = useCallback(
    (boot: BootstrapResponse) => {
      recordServerNowMs(boot.serverNowMs);
      setSessionCsrfToken(boot.session.csrfToken);
      queryClient.setQueryData(queryKeys.bootstrap, boot);
      if (import.meta.env.DEV) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.mockScenario });
      }
      setSignedOutLatched(false);
    },
    [queryClient],
  );

  const handleLogout = useCallback(async () => {
    if (isLoggingOut) return;
    setIsLoggingOut(true);
    try {
      await logoutSession();
      toast.success("已安全退出当前会话");
    } catch {
      toast.info("本地会话已清理");
    } finally {
      setIsLoggingOut(false);
      teardownToAuth();
    }
  }, [isLoggingOut, teardownToAuth]);

  const handleNavigate = useCallback(
    (to: ConsoleNavPath | "/__showcase") => {
      setMobileNavOpen(false);
      void router.navigate({ to });
    },
    [router, setMobileNavOpen],
  );

  const handleRefreshAll = useCallback(() => {
    void queryClient.invalidateQueries({
      predicate: (q) => q.queryKey[0] !== "__mock",
    });
  }, [queryClient]);

  const boot = bootstrapQuery.data;
  const isSignedOut = signedOutLatched || isSessionExpiredError(bootstrapQuery.error);
  const isAuthenticatedReady = !isSignedOut && boot !== undefined;

  useGlobalShortcuts({
    enabled: isAuthenticatedReady,
    role: boot?.session.role ?? "user",
    onToggleCommandPalette: () => setCommandOpen((prev) => !prev),
    onNavigate: (to) => handleNavigate(to),
  });

  // 1. 未登录或收到 401 SESSION_EXPIRED：直出登录/注册页（零循环）
  if (isSignedOut) {
    return <>{renderAuthPage(handleAuthenticated)}</>;
  }

  // 2. 首次尚无数据（checking）：渲染整壳同形骨架（带 data-skeleton=""）
  if (boot === undefined && bootstrapQuery.isPending) {
    return <AppShellSkeleton />;
  }

  // 3. 首次无数据即遭遇断网 / 5xx：渲染整页离线重试态
  if (boot === undefined) {
    return (
      <AppOfflineScreen
        error={bootstrapQuery.error}
        isRetrying={bootstrapQuery.isFetching}
        onRetry={() => void bootstrapQuery.refetch()}
      />
    );
  }

  // 4. Ready 常驻壳层：侧栏、顶栏、命令面板常驻于 <Outlet /> 之外，后台刷新或局部报错绝不回退骨架屏
  const viewKey = `${sessionEpoch}:${normalizeRouteSubpath(location.pathname, adminBasePath)}`;

  return (
    <div className="flex min-h-dvh bg-background text-foreground">
      <a
        href="#main"
        className="sr-only z-50 rounded-md bg-primary px-3 py-2 text-sm font-medium text-primary-foreground focus:not-sr-only focus:fixed focus:top-3 focus:left-3"
      >
        跳至主内容区
      </a>

      {/* 桌面 256px 常驻侧栏 */}
      <aside className="sticky top-0 hidden h-dvh w-64 shrink-0 overflow-y-auto bg-card shadow-card md:flex md:flex-col">
        <SidebarNav
          session={boot.session}
          summary={boot.summary}
          currentPathname={location.pathname}
          adminBasePath={adminBasePath}
          isLoggingOut={isLoggingOut}
          onLogout={() => void handleLogout()}
          onOpenChangePassword={() => {
            setChangePasswordNonce((n) => n + 1);
            setChangePasswordOpen(true);
          }}
          allowPing
        />
      </aside>

      {/* 窄屏 < md 左侧导航抽屉 */}
      <Sheet open={mobileNavOpen} onOpenChange={setMobileNavOpen}>
        <SheetContent side="left" className="w-72 p-0 sm:max-w-72">
          <SheetHeader className="sr-only">
            <SheetTitle>控制台导航菜单</SheetTitle>
            <SheetDescription>切换工作台与系统治理视图</SheetDescription>
          </SheetHeader>
          <SidebarNav
            session={boot.session}
            summary={boot.summary}
            currentPathname={location.pathname}
            adminBasePath={adminBasePath}
            isLoggingOut={isLoggingOut}
            onLogout={() => void handleLogout()}
            onOpenChangePassword={() => {
              setMobileNavOpen(false);
              setChangePasswordNonce((n) => n + 1);
              setChangePasswordOpen(true);
            }}
            onNavigate={() => setMobileNavOpen(false)}
            allowPing={false}
          />
        </SheetContent>
      </Sheet>

      {/* 右侧主列：吸顶顶栏 + L4 配方 4A 视图容器 */}
      <div className="flex min-w-0 flex-1 flex-col">
        <TopBar
          currentPathname={location.pathname}
          adminBasePath={adminBasePath}
          lastServerNowMs={boot.serverNowMs}
          hasSyncError={bootstrapQuery.isError}
          pollSec={pollSec}
          onPollSecChange={setPollSec}
          onOpenMobileNav={() => setMobileNavOpen(true)}
          onOpenCommandPalette={() => setCommandOpen(true)}
        />

        <div className="flex flex-1 flex-col gap-4 px-4 pt-2 pb-10 sm:px-6 lg:px-8">
          {bootstrapQuery.isError && (
            <div
              role="status"
              className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-warn-soft px-4 py-3 text-sm"
            >
              <div className="flex min-w-0 items-center gap-2.5">
                <TriangleAlertIcon className="size-4 shrink-0 text-warn" aria-hidden="true" />
                <span className="font-medium text-warn">管控面后台同步暂不可达</span>
                <span className="text-ink-2">当前保留本地最新缓存数据供查阅，未退出登录。</span>
              </div>
              <Button
                variant="outline"
                size="xs"
                loading={bootstrapQuery.isFetching}
                onClick={() => void bootstrapQuery.refetch()}
              >
                重试同步
              </Button>
            </div>
          )}

          <main id="main" key={viewKey} className="view-enter flex flex-1 flex-col">
            <Outlet />
          </main>
        </div>
      </div>

      {/* 顶部 14% 锚定命令面板（常驻壳层内，登出或会话过期强制收起） */}
      <CommandPalette
        open={commandOpen}
        onOpenChange={setCommandOpen}
        role={boot.session.role}
        pollSec={pollSec}
        onPollSecChange={setPollSec}
        onNavigate={handleNavigate}
        onRefreshAll={handleRefreshAll}
        onLogout={() => void handleLogout()}
      />

      {/* 左下角个人改密对话框（常驻壳层内，200ms 退场保活） */}
      <ChangePasswordDialog
        open={changePasswordOpen}
        onOpenChange={setChangePasswordOpen}
        sessionEmail={boot.session.email}
        openNonce={changePasswordNonce}
      />
    </div>
  );
}
