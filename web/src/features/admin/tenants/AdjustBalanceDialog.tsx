import { CircleAlertIcon, TriangleAlertIcon } from "lucide-react";
import { type FormEvent, useState } from "react";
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
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { ApiClientError } from "@/shared/api";
import { formatNanoUsd } from "@/shared/format";
import type { AdminUserDto } from "@/shared/types";

import { parseSignedUsdAdjustment } from "./tenantModel";
import { useAdjustTenantBalanceMutation } from "./useAdminTenants";

export interface AdjustBalanceDialogProps {
  open: boolean;
  onOpenChange: (nextOpen: boolean) => void;
  /**
   * 独立保活目标租户快照（关闭时由父组件保留最后一次快照，200ms 退场动画绝不闪空）。
   */
  targetUser: AdminUserDto | null;
  /** 打开批次计数，每次点击「手动调额」递增以重置表单草稿（零 useEffect setState）。 */
  openNonce: number;
  currentAdminId: string | undefined;
}

const PRESET_USD_DELTAS = ["+10.00", "+50.00", "+100.00", "-5.00"] as const;

export function AdjustBalanceDialog({
  open,
  onOpenChange,
  targetUser,
  openNonce,
  currentAdminId,
}: AdjustBalanceDialogProps) {
  const adjustMutation = useAdjustTenantBalanceMutation(currentAdminId);
  const resetSignature = `${openNonce}:${targetUser?.id ?? "none"}`;

  const [lastSignature, setLastSignature] = useState(resetSignature);
  const [amountDraft, setAmountDraft] = useState("");
  const [noteDraft, setNoteDraft] = useState("");
  const [submitError, setSubmitError] = useState<string | null>(null);

  if (resetSignature !== lastSignature) {
    setLastSignature(resetSignature);
    setAmountDraft("");
    setNoteDraft("");
    setSubmitError(null);
  }

  const currentBalance = targetUser?.balanceNanoUsd ?? 0;
  const parsed = parseSignedUsdAdjustment(amountDraft, currentBalance);

  const handleSubmit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!targetUser || adjustMutation.isPending) return;

    if (!parsed.ok) {
      setSubmitError(parsed.reason);
      return;
    }

    const cleanNote = noteDraft.trim();
    if (!cleanNote) {
      setSubmitError("请填写调额备注说明，以便账本审计追溯。");
      return;
    }

    setSubmitError(null);
    try {
      const res = await adjustMutation.mutateAsync({
        userId: targetUser.id,
        deltaNanoUsd: parsed.deltaNanoUsd,
        note: cleanNote,
      });
      toast.success(`已完成「${res.user.displayName}」余额调额`, {
        description: `变动 ${formatNanoUsd(parsed.deltaNanoUsd, { signed: true })} · 最新余额 ${formatNanoUsd(res.user.balanceNanoUsd)}`,
      });
      onOpenChange(false);
    } catch (err) {
      const msg =
        err instanceof ApiClientError
          ? `${err.message} (${err.code})`
          : "手动调额请求未成功，请重试。";
      setSubmitError(msg);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (adjustMutation.isPending) return;
        onOpenChange(next);
      }}
    >
      <DialogContent lockClose={adjustMutation.isPending} className="sm:max-w-md">
        <DialogHeader>
          <span className="eyebrow">BALANCE ADJUSTMENT</span>
          <DialogTitle>手动调整租户可用余额</DialogTitle>
          <DialogDescription>
            使用定点整数算术写入管理员调额账本（<code className="font-mono">admin_adjust</code>），支持正数入账与负数冲正。
          </DialogDescription>
        </DialogHeader>

        {targetUser && (
          <form onSubmit={(e) => void handleSubmit(e)} noValidate className="flex flex-col gap-4">
            {/* 目标租户快照摘要 */}
            <div className="flex items-center justify-between gap-3 rounded-lg bg-sunken p-3.5">
              <div className="flex min-w-0 items-center gap-2.5">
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
              <div className="shrink-0 text-right">
                <div className="text-xs text-muted-foreground">当前余额</div>
                <div className="font-mono text-sm font-semibold tabular-nums text-foreground">
                  {formatNanoUsd(targetUser.balanceNanoUsd)}
                </div>
              </div>
            </div>

            {/* 半输入安全正负 USD 数字草稿 */}
            <div className="flex flex-col gap-1.5">
              <div className="flex items-center justify-between gap-2">
                <Label htmlFor="adjust-balance-usd-input">正负调额金额 (USD)</Label>
                <div className="flex flex-wrap items-center gap-1">
                  {PRESET_USD_DELTAS.map((preset) => (
                    <Button
                      key={preset}
                      type="button"
                      variant="outline"
                      size="xs"
                      disabled={adjustMutation.isPending}
                      onClick={() => {
                        setAmountDraft(preset);
                        if (submitError) setSubmitError(null);
                      }}
                      className="font-mono tabular-nums"
                    >
                      {preset}
                    </Button>
                  ))}
                </div>
              </div>
              <Input
                id="adjust-balance-usd-input"
                name="deltaUsd"
                inputMode="decimal"
                autoComplete="off"
                spellCheck={false}
                placeholder="例如 +25.00 或 -5.50（保留半输入草稿不跳零）"
                value={amountDraft}
                disabled={adjustMutation.isPending}
                onChange={(e) => {
                  setAmountDraft(e.target.value);
                  if (submitError) setSubmitError(null);
                }}
                aria-invalid={submitError ? true : undefined}
                className="font-mono tabular-nums"
              />
            </div>

            {/* 预计变动与调后余额实时定点预览 */}
            <dl className="grid grid-cols-2 gap-3 rounded-lg bg-sunken p-3 text-xs">
              <div>
                <dt className="text-muted-foreground">本次纳美元变动</dt>
                <dd
                  className={cn(
                    "mt-0.5 font-mono text-sm font-semibold tabular-nums",
                    !parsed.ok
                      ? "text-muted-foreground"
                      : parsed.deltaNanoUsd > 0
                        ? "text-ok"
                        : "text-warn",
                  )}
                >
                  {parsed.ok
                    ? formatNanoUsd(parsed.deltaNanoUsd, {
                        signed: true,
                        maximumFractionDigits: 6,
                      })
                    : "—"}
                </dd>
              </div>
              <div>
                <dt className="text-muted-foreground">调额后预计余额</dt>
                <dd
                  className={cn(
                    "mt-0.5 font-mono text-sm font-semibold tabular-nums",
                    !parsed.ok
                      ? "text-muted-foreground"
                      : parsed.projectedBalanceNanoUsd < 0
                        ? "text-err"
                        : "text-foreground",
                  )}
                >
                  {parsed.ok
                    ? formatNanoUsd(parsed.projectedBalanceNanoUsd, {
                        maximumFractionDigits: 4,
                      })
                    : "—"}
                </dd>
              </div>
            </dl>

            {parsed.ok && parsed.projectedBalanceNanoUsd < 0 && (
              <div
                role="status"
                className="flex items-start gap-2 rounded-lg bg-warn-soft px-3 py-2 text-xs text-warn"
              >
                <TriangleAlertIcon className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
                <span>
                  调额后余额将低于 $0.00，该租户下游 <code className="font-mono">/v1/*</code> 请求将被准入拦截直至补足余额。
                </span>
              </div>
            )}

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="adjust-balance-note-input">调额原因备注</Label>
              <Textarea
                id="adjust-balance-note-input"
                name="note"
                rows={2}
                placeholder="填写合同单号、线下充值凭证或故障冲正说明…"
                value={noteDraft}
                disabled={adjustMutation.isPending}
                onChange={(e) => {
                  setNoteDraft(e.target.value);
                  if (submitError) setSubmitError(null);
                }}
                className="min-h-18 resize-none text-sm"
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
                disabled={adjustMutation.isPending}
                onClick={() => onOpenChange(false)}
              >
                取消
              </Button>
              <Button
                type="submit"
                variant="primary"
                loading={adjustMutation.isPending}
              >
                {adjustMutation.isPending ? "正在写入账本…" : "确认写入调额"}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}
