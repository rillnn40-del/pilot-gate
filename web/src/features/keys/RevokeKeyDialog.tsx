import { ShieldAlertIcon } from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";

import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogMedia,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { ApiClientError } from "@/shared/api";
import type { VirtualKeyDto } from "@/shared/types";

import { useRevokeKeyMutation } from "./keysApi";

export interface RevokeKeyDialogProps {
  open: boolean;
  targetKey: VirtualKeyDto | null;
  onOpenChange: (open: boolean) => void;
}

/**
 * 吊销虚拟子 Key 危险确认框（L2 第 4 节 & L3 AlertDialog 配方）：
 * - 头部左侧跨两行柔红警示图标格（AlertDialogMedia）；
 * - 严格禁止出现品牌落日渐变按钮；
 * - 提交期锁定关闭（忽略 Esc 并禁用取消按钮），DELETE 204 成功后关闭，失败留在原地供重试。
 */
export function RevokeKeyDialog({ open, targetKey, onOpenChange }: RevokeKeyDialogProps) {
  const revokeMutation = useRevokeKeyMutation();
  const [prevOpen, setPrevOpen] = useState(open);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  if (open !== prevOpen) {
    setPrevOpen(open);
    if (open) {
      setErrorMessage(null);
    }
  }

  const isSubmitting = revokeMutation.isPending;

  const handleConfirm = async () => {
    if (!targetKey || isSubmitting) return;
    setErrorMessage(null);

    try {
      await revokeMutation.mutateAsync(targetKey.id);
      toast.success(`已永久吊销子密钥「${targetKey.name}」`);
      onOpenChange(false);
    } catch (err) {
      const msg =
        err instanceof ApiClientError ? err.message : "吊销请求失败，请检查网络连接后重试";
      setErrorMessage(msg);
      toast.error("吊销子密钥失败", { description: msg });
    }
  };

  return (
    <AlertDialog
      open={open}
      onOpenChange={(next) => {
        if (!isSubmitting) {
          onOpenChange(next);
        }
      }}
    >
      <AlertDialogContent lockClose={isSubmitting}>
        <AlertDialogHeader>
          <AlertDialogMedia>
            <ShieldAlertIcon />
          </AlertDialogMedia>
          <AlertDialogTitle>确认永久吊销虚拟子 Key？</AlertDialogTitle>
          <AlertDialogDescription>
            {targetKey ? (
              <>
                即将吊销「<span className="font-medium text-foreground">{targetKey.name}</span>」
                （<code className="font-mono text-foreground">{targetKey.keyMask}</code>
                ）。吊销后所有携带该密钥的数据面请求将立即返回{" "}
                <code className="font-mono">401 invalid_api_key</code>，此操作无法撤销。
              </>
            ) : (
              "吊销后所有携带该密钥的数据面请求将立即被拒绝，此操作无法撤销。"
            )}
          </AlertDialogDescription>
        </AlertDialogHeader>

        {errorMessage && (
          <div
            role="alert"
            className="rounded-lg bg-err-soft px-3.5 py-2.5 text-xs font-medium text-err"
          >
            {errorMessage}
          </div>
        )}

        <AlertDialogFooter>
          <AlertDialogCancel disabled={isSubmitting}>取消</AlertDialogCancel>
          <AlertDialogAction
            loading={isSubmitting}
            onClick={(e) => {
              e.preventDefault();
              void handleConfirm();
            }}
          >
            {isSubmitting ? "正在吊销…" : "确认吊销"}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
