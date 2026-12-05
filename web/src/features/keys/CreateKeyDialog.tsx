import { CheckIcon, CopyIcon, KeyRoundIcon, TriangleAlertIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";

import { Badge } from "@/components/ui/badge";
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
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { ApiClientError, getAnthropicBaseUrl, getDataPlaneBaseUrl } from "@/shared/api";
import {
  copyText,
  formatInteger,
  formatNanoUsd,
  getCalibratedNowMs,
} from "@/shared/format";
import type { AvailableModelDto, CreateKeyResponse } from "@/shared/types";

import { useCreateKeyMutation } from "./keysApi";
import {
  datetimeLocalToMs,
  DEFAULT_QUOTA_LIMIT_USD,
  msToDatetimeLocal,
  normalizeModelList,
  usdNumberToNano,
} from "./keysModel";

type ExpiryPreset = "never" | "7d" | "30d" | "90d" | "custom";

const FALLBACK_MODELS: ReadonlyArray<{ modelId: string; displayName: string }> = [
  { modelId: "gpt-6.2-sol", displayName: "GPT-6.2 Sol" },
  { modelId: "gpt-6.2-astra", displayName: "GPT-6.2 Astra" },
  { modelId: "claude-opus-5-5", displayName: "Claude Opus 5.5" },
  { modelId: "claude-sonnet-5-5", displayName: "Claude Sonnet 5.5" },
  { modelId: "deepseek-v4-pro", displayName: "DeepSeek V4 Pro" },
];

export interface CreateKeyDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  availableModels: readonly AvailableModelDto[];
}

export function CreateKeyDialog({ open, onOpenChange, availableModels }: CreateKeyDialogProps) {
  const createMutation = useCreateKeyMutation();

  const rpmDraftRef = useRef<NumericDraftHandle>(null);
  const quotaDraftRef = useRef<NumericDraftHandle>(null);
  const copyTimerRef = useRef<number | null>(null);

  const [prevOpen, setPrevOpen] = useState(open);
  const [sessionEpoch, setSessionEpoch] = useState(0);

  const [name, setName] = useState("");
  const [rpmLimit, setRpmLimit] = useState(60);
  const [hasQuotaLimit, setHasQuotaLimit] = useState(false);
  const [quotaLimitUsd, setQuotaLimitUsd] = useState(DEFAULT_QUOTA_LIMIT_USD);
  const [selectedModels, setSelectedModels] = useState<string[]>([]);
  const [expiryPreset, setExpiryPreset] = useState<ExpiryPreset>("never");
  const [customExpiresInput, setCustomExpiresInput] = useState("");
  const [nameError, setNameError] = useState<string | null>(null);
  const [expiryError, setExpiryError] = useState<string | null>(null);
  const [submitError, setSubmitError] = useState<string | null>(null);

  const [createdResult, setCreatedResult] = useState<CreateKeyResponse | null>(null);
  const [copied, setCopied] = useState(false);

  // L1 一次性新建弹窗生命周期：仅在 false -> true 打开瞬间重置草稿；关闭退场动画期保留当前画面防闪空
  if (open !== prevOpen) {
    setPrevOpen(open);
    if (open) {
      setSessionEpoch((e) => e + 1);
      setName("");
      setRpmLimit(60);
      setHasQuotaLimit(false);
      setQuotaLimitUsd(DEFAULT_QUOTA_LIMIT_USD);
      setSelectedModels([]);
      setExpiryPreset("never");
      setCustomExpiresInput(msToDatetimeLocal(getCalibratedNowMs() + 14 * 86_400_000));
      setNameError(null);
      setExpiryError(null);
      setSubmitError(null);
      setCreatedResult(null);
      setCopied(false);
    }
  }

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const modelChoices = availableModels.length > 0 ? availableModels : FALLBACK_MODELS;

  const toggleModel = (modelId: string) => {
    setSelectedModels((prev) =>
      prev.includes(modelId) ? prev.filter((id) => id !== modelId) : [...prev, modelId],
    );
  };

  const resolveExpiresAtMs = (): number | null => {
    const now = getCalibratedNowMs();
    switch (expiryPreset) {
      case "never":
        return null;
      case "7d":
        return now + 7 * 86_400_000;
      case "30d":
        return now + 30 * 86_400_000;
      case "90d":
        return now + 90 * 86_400_000;
      case "custom":
        return datetimeLocalToMs(customExpiresInput);
    }
  };

  const handleCreateSubmit = async (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const committedRpm = rpmDraftRef.current?.commitDraft() ?? rpmLimit;
    const committedQuotaUsd = quotaDraftRef.current?.commitDraft() ?? quotaLimitUsd;

    const trimmedName = name.trim();
    if (!trimmedName) {
      setNameError("请输入虚拟子密钥备注名称");
      return;
    }

    const resolvedExpiresAtMs = resolveExpiresAtMs();
    if (expiryPreset === "custom" && resolvedExpiresAtMs === null) {
      setExpiryError("请选择有效的自定义到期时间");
      return;
    }

    setNameError(null);
    setExpiryError(null);
    setSubmitError(null);

    try {
      const response = await createMutation.mutateAsync({
        name: trimmedName,
        rpmLimit: committedRpm,
        quotaLimitNanoUsd: hasQuotaLimit ? usdNumberToNano(committedQuotaUsd) : null,
        allowedModels: normalizeModelList(selectedModels),
        expiresAtMs: resolvedExpiresAtMs,
      });
      setCreatedResult(response);
      setCopied(false);
      toast.success(`已签发子密钥「${response.key.name}」`);
    } catch (err) {
      if (err instanceof ApiClientError) {
        if (err.fields?.name) {
          setNameError(err.fields.name);
        }
        setSubmitError(err.message);
      } else {
        setSubmitError("签发虚拟子密钥失败，请检查网络连接后重试");
      }
    }
  };

  const handleCopyPlaintext = async () => {
    if (!createdResult) return;
    const ok = await copyText(createdResult.plaintextKey);
    if (ok) {
      setCopied(true);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        setCopied(false);
        copyTimerRef.current = null;
      }, 1600);
      toast.success(`已复制子密钥「${createdResult.key.name}」明文`);
    } else {
      toast.error("自动复制受限，请手动选中上方密钥文本框复制");
    }
  };

  const isSubmitting = createMutation.isPending;

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!isSubmitting) {
          onOpenChange(next);
        }
      }}
    >
      <DialogContent lockClose={isSubmitting} className="sm:max-w-lg">
        {createdResult ? (
          <>
            <DialogHeader>
              <span className="eyebrow">ONE-TIME SECRET ISSUED</span>
              <DialogTitle>虚拟子 Key 已生成</DialogTitle>
              <DialogDescription>
                已为「{createdResult.key.name}」签发独立网关凭证，下游可直接通过标准 OpenAI SDK 调用。
              </DialogDescription>
            </DialogHeader>

            <div className="flex flex-col gap-4">
              <div
                role="alert"
                className="flex items-start gap-2.5 rounded-lg bg-warn-soft p-3.5 text-xs text-ink-2"
              >
                <TriangleAlertIcon
                  className="mt-0.5 size-4 shrink-0 text-warn"
                  aria-hidden="true"
                />
                <div className="min-w-0">
                  <p className="font-semibold text-warn">
                    此密钥仅展示一次，关闭后无法再次查看明文
                  </p>
                  <p className="mt-0.5 text-ink-2">
                    数据库仅保存 SHA-256 摘要与脱敏掩码（{createdResult.key.keyMask}），请立即复制并妥善保管。
                  </p>
                </div>
              </div>

              <div className="flex flex-col gap-1.5">
                <Label htmlFor="created-plaintext-key">完整虚拟子密钥明文</Label>
                <div className="flex items-center gap-2">
                  <Input
                    id="created-plaintext-key"
                    readOnly
                    autoComplete="off"
                    spellCheck={false}
                    value={createdResult.plaintextKey}
                    aria-label="完整虚拟子密钥明文"
                    onFocus={(e) => e.currentTarget.select()}
                    className="font-mono text-sm select-all"
                  />
                  <Button
                    type="button"
                    variant="outline"
                    onClick={() => void handleCopyPlaintext()}
                    aria-label={copied ? "已复制明文密钥" : "复制明文密钥"}
                  >
                    {copied ? (
                      <CheckIcon className="size-4 text-ok" aria-hidden="true" />
                    ) : (
                      <CopyIcon className="size-4" aria-hidden="true" />
                    )}
                    <span>{copied ? "已复制" : "复制明文"}</span>
                  </Button>
                </div>
              </div>

              <dl className="grid grid-cols-2 gap-3 rounded-lg bg-sunken p-3.5 text-xs">
                <div>
                  <dt className="text-muted-foreground">存储掩码</dt>
                  <dd className="mt-1 font-mono text-sm text-foreground">
                    {createdResult.key.keyMask}
                  </dd>
                </div>
                <div>
                  <dt className="text-muted-foreground">RPM 速率限制</dt>
                  <dd className="mt-1 font-mono text-sm tabular-nums text-foreground">
                    {formatInteger(createdResult.key.rpmLimit)} RPM
                  </dd>
                </div>
                <div>
                  <dt className="text-muted-foreground">配额上限</dt>
                  <dd className="mt-1 font-mono text-sm tabular-nums text-foreground">
                    {createdResult.key.quotaLimitNanoUsd !== null
                      ? formatNanoUsd(createdResult.key.quotaLimitNanoUsd)
                      : "无上限 / —"}
                  </dd>
                </div>
                <div>
                  <dt className="text-muted-foreground">OpenAI / Codex Base URL</dt>
                  <dd className="mt-1 truncate font-mono text-sm text-foreground">
                    {getDataPlaneBaseUrl()}
                  </dd>
                </div>
                <div className="col-span-2 border-t pt-2.5">
                  <dt className="text-muted-foreground">
                    Claude / Anthropic Base URL（Claude Code 填此根域名，不含 /v1）
                  </dt>
                  <dd className="mt-1 truncate font-mono text-sm text-foreground">
                    {getAnthropicBaseUrl()}
                  </dd>
                </div>
              </dl>
            </div>

            <DialogFooter>
              <Button type="button" variant="primary" onClick={() => onOpenChange(false)}>
                我已妥善保存，关闭
              </Button>
            </DialogFooter>
          </>
        ) : (
          <form onSubmit={(e) => void handleCreateSubmit(e)} className="flex flex-col gap-5" noValidate>
            <DialogHeader>
              <span className="eyebrow">ISSUE SUB-KEY</span>
              <DialogTitle>创建虚拟子 Key</DialogTitle>
              <DialogDescription>
                签发 <code className="font-mono">sk-pilot-...</code> 虚拟凭证，隔离速率、预算与可用模型边界。
              </DialogDescription>
            </DialogHeader>

            <div className="flex flex-col gap-4">
              {submitError && (
                <div
                  role="alert"
                  className="rounded-lg bg-err-soft px-3.5 py-2.5 text-xs font-medium text-err"
                >
                  {submitError}
                </div>
              )}

              <div className="flex flex-col gap-1.5">
                <Label htmlFor="create-key-name">子密钥备注名称</Label>
                <Input
                  id="create-key-name"
                  value={name}
                  onChange={(e) => {
                    setName(e.target.value);
                    if (nameError) setNameError(null);
                  }}
                  placeholder="例如：生产微服务集群网关 Key"
                  aria-invalid={Boolean(nameError) || undefined}
                  aria-describedby={nameError ? "create-key-name-err" : undefined}
                  disabled={isSubmitting}
                />
                {nameError && (
                  <span id="create-key-name-err" className="text-xs text-err">
                    {nameError}
                  </span>
                )}
              </div>

              <div className="grid gap-4 sm:grid-cols-2">
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="create-key-rpm">RPM 速率上限 (1–10000)</Label>
                  <NumericDraftInput
                    key={`create-rpm-${sessionEpoch}`}
                    ref={rpmDraftRef}
                    id="create-key-rpm"
                    value={rpmLimit}
                    min={1}
                    max={10_000}
                    integer
                    onCommit={setRpmLimit}
                    disabled={isSubmitting}
                  />
                  <span className="text-xs text-muted-foreground">每分钟允许的最大请求次数</span>
                </div>

                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="create-key-expiry">有效期策略</Label>
                  <Select
                    value={expiryPreset}
                    onValueChange={(val) => setExpiryPreset(val as ExpiryPreset)}
                    disabled={isSubmitting}
                  >
                    <SelectTrigger id="create-key-expiry" aria-label="有效期策略">
                      <SelectValue placeholder="选择有效期" />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="never">永不过期</SelectItem>
                      <SelectItem value="7d">7 天后过期</SelectItem>
                      <SelectItem value="30d">30 天后过期</SelectItem>
                      <SelectItem value="90d">90 天后过期</SelectItem>
                      <SelectItem value="custom">自定义到期时间</SelectItem>
                    </SelectContent>
                  </Select>
                  {expiryPreset === "custom" && (
                    <>
                      <Input
                        id="create-key-expiry-custom"
                        type="datetime-local"
                        aria-label="自定义到期时间"
                        aria-invalid={Boolean(expiryError)}
                        value={customExpiresInput}
                        onChange={(e) => {
                          setCustomExpiresInput(e.target.value);
                          if (expiryError) setExpiryError(null);
                        }}
                        disabled={isSubmitting}
                        className="mt-1 font-mono text-xs"
                      />
                      {expiryError && (
                        <span role="alert" className="text-xs text-err">
                          {expiryError}
                        </span>
                      )}
                    </>
                  )}
                </div>
              </div>

              <div className="flex flex-col gap-3 rounded-lg bg-sunken p-3.5">
                <div className="flex items-center justify-between gap-3">
                  <div className="min-w-0">
                    <Label htmlFor="create-key-quota-switch" className="text-foreground">
                      设定独立配额上限 (USD)
                    </Label>
                    <p className="text-xs text-muted-foreground">
                      关闭时共享账户可用余额（显示为无上限 / —）
                    </p>
                  </div>
                  <Switch
                    id="create-key-quota-switch"
                    checked={hasQuotaLimit}
                    onCheckedChange={setHasQuotaLimit}
                    disabled={isSubmitting}
                  />
                </div>

                {hasQuotaLimit && (
                  <div className="flex flex-col gap-1.5 pt-1">
                    <Label htmlFor="create-key-quota-usd">子密钥累计消耗上限 (USD)</Label>
                    <NumericDraftInput
                      key={`create-quota-${sessionEpoch}`}
                      ref={quotaDraftRef}
                      id="create-key-quota-usd"
                      value={quotaLimitUsd}
                      min={0}
                      max={1_000_000}
                      integer={false}
                      onCommit={setQuotaLimitUsd}
                      disabled={isSubmitting}
                    />
                    <span className="text-xs text-muted-foreground tabular-nums">
                      定点入库限额：{formatNanoUsd(usdNumberToNano(quotaLimitUsd))}
                    </span>
                  </div>
                )}
              </div>

              <div className="flex flex-col gap-2">
                <div className="flex items-center justify-between gap-2">
                  <Label>模型白名单限制</Label>
                  {selectedModels.length > 0 ? (
                    <button
                      type="button"
                      onClick={() => setSelectedModels([])}
                      disabled={isSubmitting}
                      className="text-xs font-medium text-brand hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                    >
                      清空（恢复全部模型）
                    </button>
                  ) : (
                    <Badge variant="neutral">允许全部模型</Badge>
                  )}
                </div>

                <div
                  role="group"
                  aria-label="允许调用的模型列表"
                  className="flex flex-wrap gap-1.5 rounded-lg bg-sunken p-3"
                >
                  {modelChoices.map((model) => {
                    const checked = selectedModels.includes(model.modelId);
                    return (
                      <button
                        key={model.modelId}
                        type="button"
                        aria-pressed={checked}
                        disabled={isSubmitting}
                        onClick={() => toggleModel(model.modelId)}
                        className={
                          checked
                            ? "inline-flex items-center gap-1.5 rounded-sm bg-primary px-2.5 py-1 font-mono text-xs font-medium text-primary-foreground transition-colors focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring"
                            : "inline-flex items-center gap-1.5 rounded-sm bg-card px-2.5 py-1 font-mono text-xs text-ink-2 shadow-card transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring"
                        }
                      >
                        <span>{model.modelId}</span>
                      </button>
                    );
                  })}
                </div>
              </div>
            </div>

            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                disabled={isSubmitting}
                onClick={() => onOpenChange(false)}
              >
                取消
              </Button>
              <Button type="submit" variant="primary" loading={isSubmitting}>
                <KeyRoundIcon className="size-4" />
                <span>{isSubmitting ? "正在签发…" : "立即签发子 Key"}</span>
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}
