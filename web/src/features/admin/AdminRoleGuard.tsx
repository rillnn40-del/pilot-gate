import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { ShieldAlertIcon } from "lucide-react";
import type { ReactNode } from "react";

import { Button } from "@/components/ui/button";
import { Panel } from "@/components/ui/panel";
import { usePollInterval } from "@/shared/polling";
import { bootstrapQueryOptions } from "@/shared/queryKeys";

export interface AdminRoleGuardProps {
  children: ReactNode;
}

/**
 * 管理端视图 RBAC 守卫（L1 fluid-console-architecture 403 边界）：
 * 普通租户直接通过地址栏访问 /admin/* 时原地渲染克制的无权限提示卡，绝不崩溃或清空会话。
 */
export function AdminRoleGuard({ children }: AdminRoleGuardProps) {
  const { pollSec } = usePollInterval();
  const { data: boot } = useQuery(bootstrapQueryOptions(pollSec));

  if (boot?.session.role !== "admin") {
    return (
      <div className="mx-auto flex w-full max-w-lg flex-1 flex-col justify-center py-8">
        <Panel
          eyebrow="403 FORBIDDEN"
          title="当前账号无系统治理权限"
          description="系统治理模块仅对管理员（admin）开放。你的租户工作台会话保持有效，可返回总览继续使用。"
          bodyClassName="gap-4"
        >
          <div className="flex items-start gap-2.5 rounded-lg bg-sunken p-3.5 text-xs text-ink-2">
            <ShieldAlertIcon className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden="true" />
            <span>
              当前登录身份：<strong className="font-medium text-foreground">{boot?.session.email ?? "—"}</strong>（标准租户）
            </span>
          </div>

          <div className="flex justify-end border-t pt-3">
            <Button asChild variant="outline" size="sm">
              <Link to="/overview">返回总览与钱包</Link>
            </Button>
          </div>
        </Panel>
      </div>
    );
  }

  return <>{children}</>;
}
