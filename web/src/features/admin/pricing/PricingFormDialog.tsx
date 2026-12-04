import { useQueryClient } from "@tanstack/react-query";
import { ShieldAlertIcon } from "lucide-react";
import { useRef, useState } from "react";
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
import { Input, type NumericDraftHandle, NumericDraftInput } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { formatInteger } from "@/shared/format";
import { queryKeys } from "@/shared/queryKeys";
import type { ListPricingsResponse, ModelPricingDto } from "@/shared/types";

import {
  nanoToUsdInputNumber,
  nanoToUsdInputString,
  parseUsdDraftToNano,
} from "./model";
import { formatPricingApiError, upsertAdminPricing } from "./queries";

export type PricingDialogMode = "create" | "edit";

export interface PricingFormDialogProps {
  open: boolean;
  mode: PricingDialogMode;
  targetPricing: ModelPricingDto | null;
  existingModelIds: ReadonlySet<string>;
  onOpenChange: (open: boolean) => void;
}

interface PricingDialogSessionSnapshot {
  wasOpen: boolean;
  targetIdentity: string;
  sessionKey: number;
  mode: PricingDialogMode;
  targetPricing: ModelPricingDto | null;
}

interface PricingFormBodyProps {
  mode: PricingDialogMode;
  targetPricing: ModelPricingDto | null;
  existingModelIds: ReadonlySet<string>;
  isSubmitting: boolean;
  onSubmittingChange: (submitting: boolean) => void;
  onOpenChange: (open: boolean) => void;
}

function PricingFormBody({
  mode,
  targetPricing,
  existingModelIds,
  isSubmitting,
  onSubmittingChange,
  onOpenChange,
}: PricingFormBodyProps) {
  const queryClient = useQueryClient();
  const isEditWithTarget = mode === "edit" && targetPricing !== null;

  const [modelId, setModelId] = useState(() =>
    isEditWithTarget ? targetPricing.modelId : "",
  );
  const [displayName, setDisplayName] = useState(() =>
    isEditWithTarget ? targetPricing.displayName : "",
  );
  const [inputUsdPer1m, setInputUsdPer1m] = useState(() =>
    isEditWithTarget ? nanoToUsdInputNumber(targetPricing.inputNanoPer1m) : 0.15,
  );
  const [cachedInputUsdDraft, setCachedInputUsdDraft] = useState(() =>
    isEditWithTarget && targetPricing.cachedInputNanoPer1m !== null
      ? nanoToUsdInputString(targetPricing.cachedInputNanoPer1m)
      : "",
  );
  const [outputUsdPer1m, setOutputUsdPer1m] = useState(() =>
    isEditWithTarget ? nanoToUsdInputNumber(targetPricing.outputNanoPer1m) : 0.6,
  );
  const [enabled, setEnabled] = useState(() =>
    isEditWithTarget ? targetPricing.enabled : true,
  );

  const [modelIdError, setModelIdError] = useState<string | null>(null);
  const [displayNameError, setDisplayNameError] = useState<string | null>(null);
  const [priceError, setPriceError] = useState<string | null>(null);

  const inputPriceRef = useRef<NumericDraftHandle>(null);
  const outputPriceRef = useRef<NumericDraftHandle>(null);

  const previewInputNano = parseUsdDraftToNano(inputUsdPer1m) ?? 0;
  const trimmedCachedDraft = cachedInputUsdDraft.trim();
  const previewCachedNano =
    trimmedCachedDraft.length > 0 ? parseUsdDraftToNano(trimmedCachedDraft) : null;
  const previewOutputNano = parseUsdDraftToNano(outputUsdPer1m) ?? 0;

  const handleSubmit = async (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (isSubmitting) return;

    // 提交前通过 validateAndCommit 严格拦截非法草稿（如 "2..50"、空串或超 9 位小数），杜绝静默回退旧值
    const inRes = inputPriceRef.current
      ? inputPriceRef.current.validateAndCommit()
      : { ok: true, value: inputUsdPer1m, raw: String(inputUsdPer1m) };
    const outRes = outputPriceRef.current
      ? outputPriceRef.current.validateAndCommit()
      : { ok: true, value: outputUsdPer1m, raw: String(outputUsdPer1m) };

    setModelIdError(null);
    setDisplayNameError(null);
    setPriceError(null);

    const resolvedModelId =
      mode === "edit" && targetPricing ? targetPricing.modelId : modelId.trim();
    const trimmedDisplayName = displayName.trim();
    let hasError = false;

    if (!resolvedModelId) {
      setModelIdError("请输入逻辑模型标识（如 gpt-6.2-sol）");
      hasError = true;
    } else if (/\s/.test(resolvedModelId)) {
      setModelIdError("模型标识不能包含空白字符");
      hasError = true;
    } else if (mode === "create" && existingModelIds.has(resolvedModelId)) {
      setModelIdError("该模型标识已存在，请在目录行点击「编辑」更新单价");
      hasError = true;
    }

    if (!trimmedDisplayName) {
      setDisplayNameError("请输入模型展示名称");
      hasError = true;
    }

    const inputNanoPer1m = inRes.ok ? parseUsdDraftToNano(inRes.raw) : null;
    const outputNanoPer1m = outRes.ok ? parseUsdDraftToNano(outRes.raw) : null;
    const cachedTrimmed = cachedInputUsdDraft.trim();
    const cachedInputNanoPer1m =
      cachedTrimmed.length === 0 ? null : parseUsdDraftToNano(cachedTrimmed);

    if (inputNanoPer1m === null || outputNanoPer1m === null) {
      setPriceError("单价格式不合法，请输入非负美元数值（最多支持 9 位小数）");
      hasError = true;
    } else if (cachedTrimmed.length > 0 && cachedInputNanoPer1m === null) {
      setPriceError("缓存命中单价格式不合法，请输入非负美元数值（最多支持 9 位小数）或留空");
      hasError = true;
    }

    if (
      hasError ||
      inputNanoPer1m === null ||
      outputNanoPer1m === null ||
      (cachedTrimmed.length > 0 && cachedInputNanoPer1m === null)
    ) {
      return;
    }

    onSubmittingChange(true);
    try {
      const res = await upsertAdminPricing(resolvedModelId, {
        displayName: trimmedDisplayName,
        inputNanoPer1m,
        cachedInputNanoPer1m,
        outputNanoPer1m,
        enabled,
      });

      queryClient.setQueryData<ListPricingsResponse>(queryKeys.adminPricings, (old) => {
        if (!old) {
          return { serverNowMs: res.serverNowMs, pricings: [res.pricing] };
        }
        const exists = old.pricings.some((p) => p.modelId === res.pricing.modelId);
        return {
          serverNowMs: res.serverNowMs,
          pricings: exists
            ? old.pricings.map((p) => (p.modelId === res.pricing.modelId ? res.pricing : p))
            : [...old.pricings, res.pricing],
        };
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminPricings });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });

      toast.success(
        mode === "create"
          ? `已新增模型定价「${res.pricing.modelId}」`
          : `已更新模型「${res.pricing.modelId}」单价`,
      );
      onOpenChange(false);
    } catch (err) {
      setPriceError(formatPricingApiError(err, "保存模型定价失败"));
    } finally {
      onSubmittingChange(false);
    }
  };

  return (
    <>
      <DialogHeader>
        <span className="eyebrow">
          {mode === "create" ? "NEW MODEL PRICING" : "EDIT MODEL PRICING"}
        </span>
        <DialogTitle>{mode === "create" ? "新增模型定价" : "编辑模型单价"}</DialogTitle>
        <DialogDescription>
          输入每百万 Token 美元单价，提交时经纯字符串定点算术精确折算为整数纳美元（1 USD = 1,000,000,000 nano-USD）。
        </DialogDescription>
      </DialogHeader>

      <form onSubmit={(e) => void handleSubmit(e)} className="grid gap-4">
        {priceError && (
          <div
            role="alert"
            className="flex items-start gap-2 rounded-lg bg-err-soft p-3 text-xs text-err"
          >
            <ShieldAlertIcon className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
            <span>{priceError}</span>
          </div>
        )}

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="pricing-model-id">逻辑模型标识 (modelId)</Label>
          {mode === "edit" ? (
            <Input
              id="pricing-model-id"
              value={targetPricing?.modelId ?? modelId}
              readOnly
              className="bg-sunken font-mono"
            />
          ) : (
            <>
              <Input
                id="pricing-model-id"
                value={modelId}
                onChange={(e) => {
                  setModelId(e.target.value);
                  if (modelIdError) setModelIdError(null);
                }}
                placeholder="例如：gpt-6.2-astra 或 claude-opus-5-5"
                spellCheck={false}
                autoComplete="off"
                className="font-mono"
                aria-invalid={Boolean(modelIdError)}
                aria-describedby={modelIdError ? "pricing-model-id-err" : undefined}
                disabled={isSubmitting}
              />
              {modelIdError && (
                <p id="pricing-model-id-err" role="alert" className="text-xs text-err">
                  {modelIdError}
                </p>
              )}
            </>
          )}
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="pricing-display-name">显示名称</Label>
          <Input
            id="pricing-display-name"
            value={displayName}
            onChange={(e) => {
              setDisplayName(e.target.value);
              if (displayNameError) setDisplayNameError(null);
            }}
            placeholder="例如：GPT-6.2 Astra"
            aria-invalid={Boolean(displayNameError)}
            aria-describedby={displayNameError ? "pricing-display-name-err" : undefined}
            disabled={isSubmitting}
          />
          {displayNameError && (
            <p id="pricing-display-name-err" role="alert" className="text-xs text-err">
              {displayNameError}
            </p>
          )}
        </div>

        <div className="grid gap-3.5 sm:grid-cols-2">
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="pricing-input-usd">输入单价 (USD / 1M Tokens)</Label>
            <NumericDraftInput
              ref={inputPriceRef}
              id="pricing-input-usd"
              value={inputUsdPer1m}
              min={0}
              max={1_000_000}
              integer={false}
              maxDecimals={9}
              onCommit={setInputUsdPer1m}
              disabled={isSubmitting}
            />
            <span className="font-mono text-xs tabular-nums text-muted-foreground">
              = {formatInteger(previewInputNano)} nano-USD
            </span>
          </div>

          <div className="flex flex-col gap-1.5">
            <Label htmlFor="pricing-output-usd">输出单价 (USD / 1M Tokens)</Label>
            <NumericDraftInput
              ref={outputPriceRef}
              id="pricing-output-usd"
              value={outputUsdPer1m}
              min={0}
              max={1_000_000}
              integer={false}
              maxDecimals={9}
              onCommit={setOutputUsdPer1m}
              disabled={isSubmitting}
            />
            <span className="font-mono text-xs tabular-nums text-muted-foreground">
              = {formatInteger(previewOutputNano)} nano-USD
            </span>
          </div>

          <div className="flex flex-col gap-1.5 sm:col-span-2">
            <Label htmlFor="pricing-cached-input-usd">缓存命中单价 (USD / 1M，可选)</Label>
            <Input
              id="pricing-cached-input-usd"
              inputMode="decimal"
              value={cachedInputUsdDraft}
              onChange={(e) => {
                setCachedInputUsdDraft(e.target.value);
                if (priceError) setPriceError(null);
              }}
              placeholder="留空则跟随标准输入单价计费（如 0.075）"
              spellCheck={false}
              autoComplete="off"
              className="font-mono tabular-nums"
              disabled={isSubmitting}
            />
            <span className="font-mono text-xs tabular-nums text-muted-foreground">
              {trimmedCachedDraft.length === 0
                ? "缓存折算: 跟随标准输入单价"
                : previewCachedNano !== null
                  ? `缓存折算: ${formatInteger(previewCachedNano)} nano-USD`
                  : "缓存折算: 待输入合法非负美元单价"}
            </span>
          </div>
        </div>

        <div className="flex items-center justify-between gap-3 rounded-lg bg-sunken px-3.5 py-3">
          <div className="min-w-0">
            <Label htmlFor="pricing-enabled-switch" className="text-foreground">
              启用该模型并对外暴露
            </Label>
            <p className="text-xs text-muted-foreground">
              关闭后模型将从 /v1/models 与调试台可选列表中下线
            </p>
          </div>
          <Switch
            id="pricing-enabled-switch"
            checked={enabled}
            onCheckedChange={setEnabled}
            disabled={isSubmitting}
          />
        </div>

        <DialogFooter className="pt-1">
          <Button
            type="button"
            variant="outline"
            disabled={isSubmitting}
            onClick={() => onOpenChange(false)}
          >
            取消
          </Button>
          <Button type="submit" variant="primary" loading={isSubmitting}>
            {isSubmitting ? "正在保存…" : mode === "create" ? "创建模型定价" : "保存定价修改"}
          </Button>
        </DialogFooter>
      </form>
    </>
  );
}

export function PricingFormDialog({
  open,
  mode,
  targetPricing,
  existingModelIds,
  onOpenChange,
}: PricingFormDialogProps) {
  const [isSubmitting, setIsSubmitting] = useState(false);

  const currentIdentity = `${mode}:${mode === "edit" ? (targetPricing?.modelId ?? "") : "new"}`;
  const [snapshot, setSnapshot] = useState<PricingDialogSessionSnapshot>(() => ({
    wasOpen: open,
    targetIdentity: currentIdentity,
    sessionKey: 1,
    mode,
    targetPricing,
  }));

  // L1 浮层退场快照壳：仅在弹窗由关闭转打开、或打开期间切换编辑目标时递增 sessionKey 干净挂载内层表单；
  // 关闭时保持上一次 sessionKey 与快照不变，确保 200ms 退场过渡期间内容稳驻不闪空。
  if (open && (!snapshot.wasOpen || snapshot.targetIdentity !== currentIdentity)) {
    setSnapshot({
      wasOpen: true,
      targetIdentity: currentIdentity,
      sessionKey: snapshot.sessionKey + 1,
      mode,
      targetPricing,
    });
  } else if (!open && snapshot.wasOpen) {
    setSnapshot({
      ...snapshot,
      wasOpen: false,
    });
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!isSubmitting) onOpenChange(next);
      }}
    >
      <DialogContent lockClose={isSubmitting} className="sm:max-w-lg">
        <PricingFormBody
          key={snapshot.sessionKey}
          mode={snapshot.mode}
          targetPricing={snapshot.targetPricing}
          existingModelIds={existingModelIds}
          isSubmitting={isSubmitting}
          onSubmittingChange={setIsSubmitting}
          onOpenChange={onOpenChange}
        />
      </DialogContent>
    </Dialog>
  );
}
