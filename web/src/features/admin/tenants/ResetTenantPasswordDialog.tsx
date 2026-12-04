import { CheckIcon, CircleAlertIcon, CopyIcon, DicesIcon } from "lucide-react";
import { type FormEvent, useEffect, useRef, useState } from "react";
import { toast } from "sonner";

import { ToneAvatar } from "@/components/ui/avatar";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { PasswordInput } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ApiClientError } from "@/shared/api";
import { copyText } from "@/shared/format";
import type { AdminUserDto } from "@/shared/types";

import { generateStrongPassword } from "./tenantModel";
import { useResetTenantPasswordMutation } from "./useAdminTenants";

export interface ResetTenantPasswordDialogProps {
  open: boolean;
  onOpenChange: (nextOpen: boolean) => void;
  /** 独立保活目标租户快照，200ms 退场过渡绝不闪空。 */
  targetUser: AdminUserDto | null;
  openNonce: number;
}

function ResetPasswordFormBody({
  targetUser,
  onClose,
}: {
  targetUser: AdminUserDto;
  onClose: () => void;
}) {
  const resetMutation = useResetTenantPasswordMutation();
  const [newPassword, setNewPassword] = useState("");
  const [copied, setCopied] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const handleGenerate = () => {
    const generated = generateStrongPassword(16);
    setNewPassword(generated);
    setCopied(false);
    if (submitError) setSubmitError(null);
  };

  const handleCopy = async () => {
    if (!newPassword) return;
    const ok = await copyText(newPassword);
    if (ok) {
      setCopied(true);
      toast.success("已复制新口令到剪贴板");
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null;
        setCopied(false);
      }, 1600);
    } else {
      toast.error("复制失败，请手动选中复制");
    }
  };

  const handleSubmit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (resetMutation.isPending) return;

    if (newPassword.length < 8 || newPassword.length > 128) {
      setSubmitError("新密码长度需在 8 到 128 位之间");
      return;
    }

    setSubmitError(null);
    try {
      await resetMutation.mutateAsync({
        userId: targetUser.id,
        newPassword,
      });
      toast.success(`已重置「${targetUser.displayName}」登录密码`, {
        description: "该租户全部历史登录会话已同步吊销。",
      });
      onClose();
    } catch (err) {
      const msg =
        err instanceof ApiClientError
          ? `${err.message} (${err.code})`
          : "重置租户密码未成功，请稍后重试。";
      setSubmitError(msg);
    }
  };

  return (
    <form onSubmit={(e) => void handleSubmit(e)} noValidate className="flex flex-col gap-4">
      <div className="flex items-center gap-2.5 rounded-lg bg-sunken p-3.5">
        <ToneAvatar name={targetUser.displayName} seed={targetUser.email} size={34} />
        <div className="min-w-0">
          <div className="truncate text-sm font-medium text-foreground">
            {targetUser.displayName}
          </div>
          <div className="truncate font-mono text-xs text-muted-foreground">
            {targetUser.email}
          </div>
        </div>
      </div>

      <div className="flex flex-col gap-1.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <Label htmlFor="reset-tenant-pw-input">新登录密码 (8–128 位)</Label>
          <div className="flex items-center gap-1.5">
            <Button
              type="button"
              variant="outline"
              size="xs"
              disabled={resetMutation.isPending}
              onClick={handleGenerate}
            >
              <DicesIcon className="size-3" />
              <span>生成 16 位强口令</span>
            </Button>
            <Button
              type="button"
              variant="outline"
              size="xs"
              disabled={!newPassword || resetMutation.isPending}
              onClick={() => void handleCopy()}
            >
              {copied ? <CheckIcon className="size-3 text-ok" /> : <CopyIcon className="size-3" />}
              <span>{copied ? "已复制" : "复制口令"}</span>
            </Button>
          </div>
        </div>

        <PasswordInput
          id="reset-tenant-pw-input"
          name="newPassword"
          hiddenUsername={targetUser.email}
          autoComplete="new-password"
          placeholder="输入新密码或点击上方一键生成强口令"
          value={newPassword}
          disabled={resetMutation.isPending}
          onChange={(e) => {
            setNewPassword(e.target.value);
            if (copied) setCopied(false);
            if (submitError) setSubmitError(null);
          }}
        />
        <span className="text-xs text-muted-foreground">
          提交后将立即吊销该租户所有已登录浏览器会话，建议先复制新口令再保存。
        </span>
      </div>

      {submitError && (
        <div
          role="alert"
          className="flex items-start gap-2 rounded-lg bg-err-soft px-3 py-2 text-xs text-err"
        >
          <CircleAlertIcon className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
          <span className="min-w-0 break-words font-medium">{submitError}</span>
        </div>
      )}

      <DialogFooter className="border-t pt-4">
        <Button
          type="button"
          variant="outline"
          disabled={resetMutation.isPending}
          onClick={onClose}
        >
          取消
        </Button>
        <Button type="submit" variant="primary" loading={resetMutation.isPending}>
          {resetMutation.isPending ? "正在重置…" : "确认重置密码"}
        </Button>
      </DialogFooter>
    </form>
  );
}

export function ResetTenantPasswordDialog({
  open,
  onOpenChange,
  targetUser,
  openNonce,
}: ResetTenantPasswordDialogProps) {
  const sessionKey = `${openNonce}:${targetUser?.id ?? "none"}`;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <span className="eyebrow">TENANT PASSWORD RESET</span>
          <DialogTitle>重置租户登录密码</DialogTitle>
          <DialogDescription>
            为租户设置新登录口令并强制注销其当前全部活跃会话。
          </DialogDescription>
        </DialogHeader>

        {targetUser && (
          <ResetPasswordFormBody
            key={sessionKey}
            targetUser={targetUser}
            onClose={() => onOpenChange(false)}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}
