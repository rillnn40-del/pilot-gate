import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  createRootRoute,
  createRoute,
  createRouter,
  Link,
  Outlet,
  redirect,
  RouterProvider,
} from "@tanstack/react-router";

import { AppShell } from "@/components/shell";
import { Button } from "@/components/ui/button";
import { MotionRoot } from "@/components/ui/motion";
import { Panel } from "@/components/ui/panel";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";
import {
  ChannelsPage,
  LiveTrafficPage,
  PricingPage,
  TenantsPage,
} from "@/features/admin";
import { AuthPage } from "@/features/auth";
import { KeysPage } from "@/features/keys";
import { LogsPage } from "@/features/logs";
import { OverviewPage } from "@/features/overview";
import { PlaygroundPage } from "@/features/playground";
import { ShowcasePage } from "@/features/showcase/ShowcasePage";
import { resolveAdminBasePath } from "@/shared/format";
import { shouldRetryQuery } from "@/shared/queryKeys";

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      refetchOnWindowFocus: false,
      staleTime: 10_000,
      retry: shouldRetryQuery,
    },
  },
});

function NotFoundView() {
  return (
    <div className="flex min-h-dvh items-center justify-center bg-background px-4 text-foreground">
      <Panel
        eyebrow="404 NOT FOUND"
        title="未找到对应的控制台视图"
        description="请检查访问地址或返回控制台总览。"
        className="max-w-md"
      >
        <div className="flex justify-end pt-2">
          <Button asChild variant="outline">
            <Link to="/overview">返回总览与钱包</Link>
          </Button>
        </div>
      </Panel>
    </div>
  );
}

function AuthenticatedShellOutlet() {
  return <AppShell renderAuthPage={(onAuthenticated) => <AuthPage onAuthenticated={onAuthenticated} />} />;
}

const rootRoute = createRootRoute({
  component: () => (
    <>
      <Outlet />
      <Toaster />
    </>
  ),
  notFoundComponent: NotFoundView,
});

const shellRoute = createRoute({
  getParentRoute: () => rootRoute,
  id: "_shell",
  component: AuthenticatedShellOutlet,
});

const indexRoute = createRoute({
  getParentRoute: () => shellRoute,
  path: "/",
  beforeLoad: () => {
    throw redirect({ to: "/overview", replace: true });
  },
});

const overviewRoute = createRoute({
  getParentRoute: () => shellRoute,
  path: "/overview",
  component: OverviewPage,
});

const keysRoute = createRoute({
  getParentRoute: () => shellRoute,
  path: "/keys",
  component: KeysPage,
});

const playgroundRoute = createRoute({
  getParentRoute: () => shellRoute,
  path: "/playground",
  component: PlaygroundPage,
});

const logsRoute = createRoute({
  getParentRoute: () => shellRoute,
  path: "/logs",
  component: LogsPage,
});

const adminChannelsRoute = createRoute({
  getParentRoute: () => shellRoute,
  path: "/admin/channels",
  component: ChannelsPage,
});

const adminPricingRoute = createRoute({
  getParentRoute: () => shellRoute,
  path: "/admin/pricing",
  component: PricingPage,
});

const adminTenantsRoute = createRoute({
  getParentRoute: () => shellRoute,
  path: "/admin/tenants",
  component: TenantsPage,
});

const adminLiveRoute = createRoute({
  getParentRoute: () => shellRoute,
  path: "/admin/live",
  component: LiveTrafficPage,
});

const routeTree = rootRoute.addChildren([
  shellRoute.addChildren([
    indexRoute,
    overviewRoute,
    keysRoute,
    playgroundRoute,
    logsRoute,
    adminChannelsRoute,
    adminPricingRoute,
    adminTenantsRoute,
    adminLiveRoute,
  ]),
  ...(import.meta.env.DEV
    ? [
        createRoute({
          getParentRoute: () => rootRoute,
          path: "/__showcase",
          component: ShowcasePage,
        }),
      ]
    : []),
]);

if (typeof window !== "undefined" && window.location.pathname.includes("//")) {
  const collapsedPath = window.location.pathname.replace(/\/{2,}/g, "/");
  if (collapsedPath.startsWith("/") && !collapsedPath.startsWith("//")) {
    window.history.replaceState(
      window.history.state,
      "",
      `${collapsedPath}${window.location.search}${window.location.hash}`,
    );
  }
}

const router = createRouter({
  routeTree,
  basepath: resolveAdminBasePath(),
  defaultPreload: "intent",
});

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}

export function App() {
  return (
    <QueryClientProvider client={queryClient}>
      <TooltipProvider delayDuration={200}>
        <MotionRoot>
          <RouterProvider router={router} />
        </MotionRoot>
      </TooltipProvider>
    </QueryClientProvider>
  );
}

export default App;
