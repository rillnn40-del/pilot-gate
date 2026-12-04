import { RotateCcwIcon } from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import { switchMockScenario } from "@/shared/api";

export interface DevDemoPreset {
  mode: "login" | "register";
  email: string;
  password: string;
  displayName?: string;
  inviteCode?: string;
}

interface DevDemoBarProps {
  onApplyPreset: (preset: DevDemoPreset) => void;
}

/**
 * 仅在 import.meta.env.DEV 挂载的开发演示快捷栏（生产构建经 Rolldown DCE 完整剔除）。
 * AUTH_DEV_DEMO_SENTINEL
 */
export function DevDemoBar({ onApplyPreset }: DevDemoBarProps) {
  const [resetting, setResetting] = useState(false);

  const handleRestoreDefaultScenario = async () => {
    setResetting(true);
    try {
      await switchMockScenario("default");
      toast.success("已恢复有状态 Mock 为默认场景");
    } catch {
      toast.error("无法连接开发态 Mock 场景接口");
    } finally {
      setResetting(false);
    }
  };

  return (
    <div className="flex flex-col gap-2 rounded-lg bg-sunken p-3 text-xs">
      <div className="flex items-center justify-between gap-2">
        <span className="font-pixel text-pixel tracking-[1px] text-muted-foreground">
          DEV QUICK FILL
        </span>
        <Button
          type="button"
          variant="ghost"
          size="xs"
          loading={resetting}
          onClick={() => void handleRestoreDefaultScenario()}
        >
          <RotateCcwIcon className="size-3" />
          <span>恢复默认 Mock</span>
        </Button>
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        <Button
          type="button"
          variant="outline"
          size="xs"
          onClick={() =>
            onApplyPreset({
              mode: "login",
              email: "admin@pilot.local",
              password: "pilot-admin-123",
            })
          }
        >
          填入演示管理员
        </Button>
        <Button
          type="button"
          variant="outline"
          size="xs"
          onClick={() =>
            onApplyPreset({
              mode: "login",
              email: "alice@pilot.local",
              password: "pilot-user-123",
            })
          }
        >
          填入演示租户
        </Button>
        <Button
          type="button"
          variant="outline"
          size="xs"
          onClick={() =>
            onApplyPreset({
              mode: "register",
              inviteCode: "PILOT-INV-2026A",
              email: "new.dev@pilot.local",
              displayName: "Dev Builder",
              password: "pilot-member-123",
            })
          }
        >
          填入演示邀请码
        </Button>
      </div>
    </div>
  );
}
