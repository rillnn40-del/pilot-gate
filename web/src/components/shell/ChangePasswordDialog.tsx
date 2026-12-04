import { CircleAlertIcon } from "lucide-react";
import { type FormEvent, useState } from "react";
import { toast } from "sonner";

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
import { ApiClientError, changeOwnPassword } from "@/shared/api";

export interface ChangePasswordDialogProps {
  open: boolean;
  onOpenChange: (nextOpen: boolean) => void;
  sessionEmail: string;
  openNonce: number;
}

function ChangePasswordFormBody({
  sessionEmail,
  isSubmitting,
  setIsSubmitting,
  onClose,
}: {
  sessionEmail: string;
  isSubmitting: boolean;
  setIsSubmitting: (next: boolean) => void;
  onClose: () => void;
}) {
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [submitError, setSubmitError] = useState<string | null>(null);

  const handleSubmit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (isSubmitting) return;

    if (!currentPassword) {
      setSubmitError("请输入当前登录密码");
      return;
    }
    if (newPassword.length < 8 || newPassword.length > 128) {
      setSubmitError("新密码长度需在 8 到 128 位之间");
      return;
    }
    if (newPassword === currentPassword) {
      setSubmitError("新密码不能与当前密码相同");
      return;
    }
    if (confirmPassword !== newPassword) {
      setSubmitError("两次输入的新密码不一致");
      return;
    }

    setSubmitError(null);
    setIsSubmitting(true);
    try {
      await changeOwnPassword({
        currentPassword,
        newPassword,
      });
      toast.success("登录密码已修改", {
        description: "当前会话保持有效，其他设备上的历史会话已自动下线。",
      });
      onClose();
    } catch (err) {
      const msg =
        err instanceof ApiClientError
          ? err.message || "修改密码未成功，请核对当前密码后重试。"
          : "修改密码请求失败，请检查网络连接后重试。";
      setSubmitError(msg);
    } finally {
      setIsSubmitting(false);
    }
  };

  return (
    <form onSubmit={(e) => void handleSubmit(e)} noValidate className="flex flex-col gap-4">
      <div className="flex flex-col gap-1.5">
        <Label htmlFor="self-pw-current">当前登录密码</Label>
        <PasswordInput
          id="self-pw-current"
          name="currentPassword"
          hiddenUsername={sessionEmail}
          autoComplete="current-password"
          placeholder="输入当前正在使用的密码"
          value={currentPassword}
          disabled={isSubmitting}
          onChange={(e) => {
            setCurrentPassword(e.target.value);
            if (submitError) setSubmitError(null);
          }}
        />
      </div>

      <div className="flex flex-col gap-1.5">
        <Label htmlFor="self-pw-new">新登录密码</Label>
        <PasswordInput
          id="self-pw-new"
          name="newPassword"
          autoComplete="new-password"
          placeholder="至少 8 位字符，避免常见弱口令"
          value={newPassword}
          disabled={isSubmitting}
          onChange={(e) => {
            setNewPassword(e.target.value);
            if (submitError) setSubmitError(null);
          }}
        />
      </div>

      <div className="flex flex-col gap-1.5">
        <Label htmlFor="self-pw-confirm">确认新密码</Label>
        <PasswordInput
          id="self-pw-confirm"
          name="confirmPassword"
          autoComplete="new-password"
          placeholder="再次输入新登录密码"
          value={confirmPassword}
          disabled={isSubmitting}
          onChange={(e) => {
            setConfirmPassword(e.target.value);
            if (submitError) setSubmitError(null);
          }}
        />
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
          disabled={isSubmitting}
          onClick={onClose}
        >
          取消
        </Button>
        <Button type="submit" variant="primary" loading={isSubmitting}>
          {isSubmitting ? "正在更新…" : "确认修改密码"}
        </Button>
      </DialogFooter>
    </form>
  );
}

export function ChangePasswordDialog({
  open,
  onOpenChange,
  sessionEmail,
  openNonce,
}: ChangePasswordDialogProps) {
  const [isSubmitting, setIsSubmitting] = useState(false);
  const sessionKey = `${openNonce}:${sessionEmail}`;

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!isSubmitting) onOpenChange(next);
      }}
    >
      <DialogContent lockClose={isSubmitting} className="sm:max-w-md">
        <DialogHeader>
          <span className="eyebrow">ACCOUNT SECURITY</span>
          <DialogTitle>修改登录密码</DialogTitle>
          <DialogDescription>
            更新账号 <code className="font-mono text-ink-2">{sessionEmail}</code>{" "}
            的登录密码；修改成功后将保留当前窗口登录状态并下线其他设备会话。
          </DialogDescription>
        </DialogHeader>

        <ChangePasswordFormBody
          key={sessionKey}
          sessionEmail={sessionEmail}
          isSubmitting={isSubmitting}
          setIsSubmitting={setIsSubmitting}
          onClose={() => onOpenChange(false)}
        />
      </DialogContent>
    </Dialog>
  );
}
