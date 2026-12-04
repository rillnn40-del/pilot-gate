import { CircleAlertIcon, TicketCheckIcon } from "lucide-react";
import { type FormEvent, type RefObject, useState } from "react";
import { toast } from "sonner";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Panel } from "@/components/ui/panel";
import { ApiClientError } from "@/shared/api";
import { formatNanoUsd } from "@/shared/format";
import type { RedeemResponse } from "@/shared/types";

import { useRedeemVoucherMutation } from "./useWalletOverview";
import { normalizeRedeemCodeInput } from "./walletModel";

export interface RedeemCodePanelProps {
  inputRef?: RefObject<HTMLInputElement | null>;
}

function formatRedeemErrorMessage(error: unknown): string {
  if (error instanceof ApiClientError) {
    if (error.status === 409 || error.code === "CONFLICT_ALREADY_USED") {
      return "该兑换码已被核销使用，每枚券码仅限单次入账（409 CONFLICT_ALREADY_USED）。";
    }
    if (error.code === "CODE_INVALID") {
      return "兑换码不存在、格式无效或已超过有效期，请核对后重试（400 CODE_INVALID）。";
    }
    if (error.code === "VALIDATION_FAILED") {
      const fieldMsg = error.fields?.["code"];
      return fieldMsg ?? error.message;
    }
    if (error.status === 429 && error.retryAfterSec) {
      return `操作过于频繁，请在 ${error.retryAfterSec} 秒后重试。`;
    }
    return `${error.message} (${error.code})`;
  }
  return "核销请求未能完成，请检查网络连接后重试。";
}

export function RedeemCodePanel({ inputRef }: RedeemCodePanelProps) {
  const redeemMutation = useRedeemVoucherMutation();
  const [codeDraft, setCodeDraft] = useState("");
  const [inlineError, setInlineError] = useState<string | null>(null);
  const [lastReceipt, setLastReceipt] = useState<RedeemResponse | null>(null);

  const handleSubmit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (redeemMutation.isPending) return;

    const normalized = normalizeRedeemCodeInput(codeDraft);
    if (!normalized) {
      setInlineError("请输入要核销的面额兑换码（例如 RDM-XXXX 或 PILOT-GIFT-10USD）。");
      inputRef?.current?.focus();
      return;
    }

    setInlineError(null);
    try {
      const res = await redeemMutation.mutateAsync(normalized);
      setCodeDraft("");
      setLastReceipt(res);
      toast.success("兑换码核销入账成功", {
        description: `入账 ${formatNanoUsd(res.redeemedNanoUsd, { signed: true })} · 当前可用余额 ${formatNanoUsd(res.balanceNanoUsd)}`,
      });
    } catch (err) {
      setInlineError(formatRedeemErrorMessage(err));
    }
  };

  return (
    <Panel
      eyebrow="REDEEM VOUCHER"
      title="兑换码即时核销"
      action={<Badge variant="neutral">单写事务原子入账</Badge>}
      description="输入管理员发放的面额兑换码（支持 RDM-... / PILOT-GIFT-...），核销后实时计入可用余额。"
      errorHighlight={Boolean(inlineError)}
      bodyClassName="gap-4"
    >
      <form onSubmit={(e) => void handleSubmit(e)} noValidate className="flex flex-col gap-3">
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="wallet-redeem-code-input">面额兑换码</Label>
          <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
            <Input
              ref={inputRef}
              id="wallet-redeem-code-input"
              name="redeemCode"
              value={codeDraft}
              onChange={(e) => {
                setCodeDraft(normalizeRedeemCodeInput(e.target.value));
                if (inlineError) setInlineError(null);
              }}
              placeholder="RDM-2026-XXXX 或 PILOT-GIFT-10USD"
              autoComplete="off"
              autoCapitalize="characters"
              spellCheck={false}
              disabled={redeemMutation.isPending}
              aria-invalid={inlineError ? true : undefined}
              aria-describedby={inlineError ? "wallet-redeem-inline-error" : undefined}
              className="font-mono tracking-wide uppercase sm:flex-1"
            />
            {/* 全视图唯一落日渐变主按钮 (bg-cta + text-on-sun 墨色字) */}
            <Button
              type="submit"
              variant="cta"
              loading={redeemMutation.isPending}
              className="sm:w-auto"
            >
              <TicketCheckIcon />
              <span>{redeemMutation.isPending ? "正在核销…" : "立即核销充值"}</span>
            </Button>
          </div>
        </div>

        {inlineError && (
          <div
            id="wallet-redeem-inline-error"
            role="alert"
            className="flex items-start gap-2 rounded-lg bg-err-soft px-3 py-2 text-xs text-err"
          >
            <CircleAlertIcon className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
            <span className="min-w-0 break-words font-medium">{inlineError}</span>
          </div>
        )}
      </form>

      {lastReceipt ? (
        <div
          role="status"
          className="mt-auto flex flex-wrap items-center justify-between gap-2 rounded-lg bg-sunken px-3.5 py-2.5 text-xs"
        >
          <div className="flex min-w-0 items-center gap-2">
            <Badge variant="ok" dot>
              最新入账
            </Badge>
            <code className="min-w-0 truncate font-mono text-foreground">
              {lastReceipt.ledgerItem.refId ?? "—"}
            </code>
          </div>
          <span className="font-mono font-semibold tabular-nums text-ok">
            {formatNanoUsd(lastReceipt.redeemedNanoUsd, { signed: true })}
          </span>
        </div>
      ) : (
        <div className="mt-auto flex items-center justify-between gap-2 border-t pt-3 text-xs text-muted-foreground">
          <span>输入自动转大写并过滤多余空格</span>
          <span className="font-mono tabular-nums">1 USD = 10⁹ nano</span>
        </div>
      )}
    </Panel>
  );
}
