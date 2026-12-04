import { useQueryClient } from "@tanstack/react-query";
import { RefreshCwIcon, RotateCcwIcon, SaveIcon, TriangleAlertIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useForm, useWatch } from "react-hook-form";
import { toast } from "sonner";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input, type NumericDraftHandle, NumericDraftInput } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Switch } from "@/components/ui/switch";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { ApiClientError } from "@/shared/api";
import { formatNanoUsd } from "@/shared/format";
import { queryKeys } from "@/shared/queryKeys";
import type { AvailableModelDto, ListKeysResponse, VirtualKeyDto } from "@/shared/types";

import { fetchVirtualKeys, useUpdateKeyMutation } from "./keysApi";
import {
  DEFAULT_QUOTA_LIMIT_USD,
  diffKeyEditDraft,
  type KeyEditDraft,
  summarizeKeyConflictDiff,
  toKeyEditDraft,
  toUpdateKeyPayload,
  usdNumberToNano,
} from "./keysModel";

const FALLBACK_MODELS: ReadonlyArray<{ modelId: string; displayName: string }> = [
  { modelId: "gpt-6.2-sol", displayName: "GPT-6.2 Sol" },
  { modelId: "gpt-6.2-astra", displayName: "GPT-6.2 Astra" },
  { modelId: "claude-opus-5-5", displayName: "Claude Opus 5.5" },
  { modelId: "claude-sonnet-5-5", displayName: "Claude Sonnet 5.5" },
  { modelId: "deepseek-v4-pro", displayName: "DeepSeek V4 Pro" },
];

const EMPTY_DRAFT: KeyEditDraft = {
  name: "",
  enabled: true,
  rpmLimit: 60,
  hasQuotaLimit: false,
  quotaLimitUsd: DEFAULT_QUOTA_LIMIT_USD,
  allowedModels: [],
  expiresAtInput: "",
};

function DirtyFieldDot({ visible }: { visible: boolean }) {
  if (!visible) return null;
  return (
    <span
      role="img"
      aria-label="已修改"
      className="inline-block size-1.5 shrink-0 bg-sun-3"
    />
  );
}

export interface EditKeySheetProps {
  open: boolean;
  editingKeyId: string | null;
  keys: readonly VirtualKeyDto[] | undefined;
  availableModels: readonly AvailableModelDto[];
  onOpenChange: (open: boolean) => void;
}

export function EditKeySheet({
  open,
  editingKeyId,
  keys,
  availableModels,
  onOpenChange,
}: EditKeySheetProps) {
  const queryClient = useQueryClient();
  const updateMutation = useUpdateKeyMutation();

  const rpmDraftRef = useRef<NumericDraftHandle>(null);
  const quotaDraftRef = useRef<NumericDraftHandle>(null);

  const liveKey = editingKeyId && keys ? (keys.find((k) => k.id === editingKeyId) ?? null) : null;

  // L1 退场保活快照：即使关闭抽屉或实体刚刚被吊销，200ms 滑出动画期间仍保留最后一次已知内容不闪空
  const [retainedKey, setRetainedKey] = useState<VirtualKeyDto | null>(liveKey);
  if (liveKey && liveKey !== retainedKey) {
    setRetainedKey(liveKey);
  }

  // 当前编辑会话的乐观锁基线实体
  const [baseKey, setBaseKey] = useState<VirtualKeyDto | null>(liveKey);
  const [prevSessionSig, setPrevSessionSig] = useState<string>("");
  const [draftResetEpoch, setDraftResetEpoch] = useState(0);
  const [conflictLatched, setConflictLatched] = useState(false);
  const [isForcingOverwrite, setIsForcingOverwrite] = useState(false);
  const [isReloadingLatest, setIsReloadingLatest] = useState(false);
  const [nameError, setNameError] = useState<string | null>(null);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [rpmDraftDirty, setRpmDraftDirty] = useState(false);
  const [quotaDraftDirty, setQuotaDraftDirty] = useState(false);

  const form = useForm<KeyEditDraft>({
    defaultValues: liveKey ? toKeyEditDraft(liveKey) : EMPTY_DRAFT,
  });

  const watchedValues = useWatch({ control: form.control });
  const currentDraft: KeyEditDraft = {
    name: watchedValues.name ?? "",
    enabled: watchedValues.enabled ?? true,
    rpmLimit: watchedValues.rpmLimit ?? 60,
    hasQuotaLimit: watchedValues.hasQuotaLimit ?? false,
    quotaLimitUsd: watchedValues.quotaLimitUsd ?? DEFAULT_QUOTA_LIMIT_USD,
    allowedModels: watchedValues.allowedModels ? [...watchedValues.allowedModels] : [],
    expiresAtInput: watchedValues.expiresAtInput ?? "",
  };

  const effectiveEntity = baseKey ?? retainedKey;
  const baseDirtySummary = effectiveEntity
    ? diffKeyEditDraft(currentDraft, effectiveEntity)
    : { isDirty: false, dirtyCount: 0, dirtyFields: new Set<never>() };
  const hasPendingNumericDraft = rpmDraftDirty || (currentDraft.hasQuotaLimit && quotaDraftDirty);
  const dirtySummary = {
    isDirty: baseDirtySummary.isDirty || hasPendingNumericDraft,
    dirtyCount: Math.max(baseDirtySummary.dirtyCount, hasPendingNumericDraft ? 1 : 0),
    dirtyFields: baseDirtySummary.dirtyFields,
  };

  // 打开抽屉或切换编辑目标实体时重置会话基线
  const currentSessionSig = open && editingKeyId ? `open:${editingKeyId}` : `closed:${editingKeyId ?? ""}`;
  if (currentSessionSig !== prevSessionSig) {
    setPrevSessionSig(currentSessionSig);
    if (open && liveKey) {
      setBaseKey(liveKey);
      setConflictLatched(false);
      setNameError(null);
      setSubmitError(null);
      setRpmDraftDirty(false);
      setQuotaDraftDirty(false);
      setDraftResetEpoch((e) => e + 1);
    }
  } else if (
    open &&
    liveKey &&
    baseKey &&
    liveKey.id === baseKey.id &&
    (liveKey.version !== baseKey.version || liveKey.updatedAtMs !== baseKey.updatedAtMs) &&
    !dirtySummary.isDirty &&
    !conflictLatched
  ) {
    // L2 后台轮询守卫：仅当 !isDirty 且无冲突锁定时，渲染期对齐最新轮询基线（零 effect 内 setState）
    setBaseKey(liveKey);
    setRpmDraftDirty(false);
    setQuotaDraftDirty(false);
    setDraftResetEpoch((e) => e + 1);
  }

  // 当基线实体合法切换或非脏轮询对齐时，同步写入 react-hook-form 外部 store
  const baselineResetKey = baseKey ? `${baseKey.id}:${baseKey.version}:${baseKey.updatedAtMs}` : "";
  useEffect(() => {
    if (open && baseKey) {
      form.reset(toKeyEditDraft(baseKey));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, baselineResetKey]);

  // 若打开期间对应实体在后台被吊销删除，安全收起抽屉（retainedKey 维持退场画面不闪空）
  useEffect(() => {
    if (open && keys !== undefined && editingKeyId !== null && liveKey === null) {
      onOpenChange(false);
    }
  }, [open, keys, editingKeyId, liveKey, onOpenChange]);

  const hasProactiveConflict = Boolean(
    dirtySummary.isDirty && liveKey && baseKey && liveKey.id === baseKey.id && liveKey.version > baseKey.version,
  );
  const showConflictBanner = conflictLatched || hasProactiveConflict;
  const latestServerKey = liveKey ?? effectiveEntity;

  const conflictSummary =
    showConflictBanner && baseKey && latestServerKey
      ? summarizeKeyConflictDiff(currentDraft, baseKey, latestServerKey)
      : null;

  const modelChoices = availableModels.length > 0 ? availableModels : FALLBACK_MODELS;

  const getCommittedDraftSnapshot = (): KeyEditDraft => {
    const committedRpm = rpmDraftRef.current?.commitDraft() ?? form.getValues("rpmLimit");
    const committedQuotaUsd =
      quotaDraftRef.current?.commitDraft() ?? form.getValues("quotaLimitUsd");
    form.setValue("rpmLimit", committedRpm, { shouldDirty: true });
    form.setValue("quotaLimitUsd", committedQuotaUsd, { shouldDirty: true });
    return {
      ...form.getValues(),
      rpmLimit: committedRpm,
      quotaLimitUsd: committedQuotaUsd,
    };
  };

  const refetchAuthoritativeKey = async (targetId: string): Promise<VirtualKeyDto | null> => {
    const fresh = await fetchVirtualKeys();
    queryClient.setQueryData<ListKeysResponse>(queryKeys.keys, fresh);
    return fresh.keys.find((k) => k.id === targetId) ?? null;
  };

  const handleRevertDraft = () => {
    if (!baseKey) return;
    form.reset(toKeyEditDraft(baseKey));
    setRpmDraftDirty(false);
    setQuotaDraftDirty(false);
    setDraftResetEpoch((e) => e + 1);
    setNameError(null);
    setSubmitError(null);
    toast.info("已还原未保存的本地修改");
  };

  const handleReloadLatest = async () => {
    if (!effectiveEntity) return;
    setIsReloadingLatest(true);
    setSubmitError(null);
    try {
      const authoritative =
        liveKey && baseKey && liveKey.version > baseKey.version
          ? liveKey
          : await refetchAuthoritativeKey(effectiveEntity.id);
      if (!authoritative) {
        toast.error("该子密钥已被删除");
        onOpenChange(false);
        return;
      }
      setBaseKey(authoritative);
      setRetainedKey(authoritative);
      setConflictLatched(false);
      setNameError(null);
      setRpmDraftDirty(false);
      setQuotaDraftDirty(false);
      form.reset(toKeyEditDraft(authoritative));
      setDraftResetEpoch((e) => e + 1);
      toast.info(`已加载服务端最新配置（v${authoritative.version}）`);
    } catch {
      setSubmitError("拉取最新配置失败，请重试");
    } finally {
      setIsReloadingLatest(false);
    }
  };

  const handleSave = async (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!baseKey) return;

    const draft = getCommittedDraftSnapshot();
    if (!draft.name.trim()) {
      setNameError("子密钥名称不能为空");
      return;
    }

    const currentDiff = diffKeyEditDraft(draft, baseKey);
    if (!currentDiff.isDirty) return;

    setNameError(null);
    setSubmitError(null);

    try {
      const res = await updateMutation.mutateAsync({
        id: baseKey.id,
        payload: toUpdateKeyPayload(draft, baseKey, baseKey.version),
      });
      setBaseKey(res.key);
      setRetainedKey(res.key);
      setConflictLatched(false);
      form.reset(toKeyEditDraft(res.key));
      setDraftResetEpoch((ep) => ep + 1);
      toast.success(`已保存子密钥「${res.key.name}」（v${res.key.version}）`);
      onOpenChange(false);
    } catch (err) {
      if (
        err instanceof ApiClientError &&
        (err.status === 412 || err.code === "CONFLICT_STALE_VERSION")
      ) {
        setConflictLatched(true);
        try {
          await refetchAuthoritativeKey(baseKey.id);
        } catch {
          /* 保留冲突条供用户手动加载或覆盖 */
        }
        return;
      }
      if (err instanceof ApiClientError) {
        setSubmitError(err.message);
      } else {
        setSubmitError("保存配置失败，请稍后重试");
      }
    }
  };

  const handleForceOverwrite = async () => {
    if (!baseKey) return;
    const draft = getCommittedDraftSnapshot();
    if (!draft.name.trim()) {
      setNameError("子密钥名称不能为空");
      return;
    }

    setIsForcingOverwrite(true);
    setNameError(null);
    setSubmitError(null);

    try {
      const latest =
        liveKey && liveKey.version > baseKey.version
          ? liveKey
          : await refetchAuthoritativeKey(baseKey.id);
      if (!latest) {
        toast.error("该子密钥已被删除");
        onOpenChange(false);
        return;
      }

      const res = await updateMutation.mutateAsync({
        id: latest.id,
        payload: toUpdateKeyPayload(draft, latest, latest.version),
      });
      setBaseKey(res.key);
      setRetainedKey(res.key);
      setConflictLatched(false);
      form.reset(toKeyEditDraft(res.key));
      setDraftResetEpoch((ep) => ep + 1);
      toast.success(`已以最新版本号强制覆盖「${res.key.name}」（v${res.key.version}）`);
      onOpenChange(false);
    } catch (err) {
      if (
        err instanceof ApiClientError &&
        (err.status === 412 || err.code === "CONFLICT_STALE_VERSION")
      ) {
        setConflictLatched(true);
        try {
          await refetchAuthoritativeKey(baseKey.id);
        } catch {
          /* ignore */
        }
      } else if (err instanceof ApiClientError) {
        setSubmitError(err.message);
      } else {
        setSubmitError("强制覆盖提交失败，请重试");
      }
    } finally {
      setIsForcingOverwrite(false);
    }
  };

  const isBusy = updateMutation.isPending || isForcingOverwrite || isReloadingLatest;
  const saveDisabled = !dirtySummary.isDirty || isBusy;
  const disabledSaveReason = "尚未修改任何配置";

  const toggleAllowedModel = (modelId: string) => {
    const prev = form.getValues("allowedModels");
    const next = prev.includes(modelId)
      ? prev.filter((id) => id !== modelId)
      : [...prev, modelId];
    form.setValue("allowedModels", next, { shouldDirty: true });
  };

  return (
    <Sheet
      open={open}
      onOpenChange={(next) => {
        if (!isBusy) {
          onOpenChange(next);
        }
      }}
    >
      <SheetContent side="right" className="sm:max-w-lg">
        {effectiveEntity ? (
          <form
            onSubmit={(e) => void handleSave(e)}
            className="flex min-h-full flex-col gap-5"
            noValidate
          >
            <SheetHeader>
              <div className="flex flex-wrap items-center gap-2">
                <span className="eyebrow">EDIT VIRTUAL KEY</span>
                <Badge variant="outline" pixel>
                  v{effectiveEntity.version}
                </Badge>
                {/* (a) 脏表单三联反馈之 1：头部警告徽标 (aria-live="polite") */}
                <div aria-live="polite" className="inline-flex items-center">
                  {dirtySummary.isDirty && (
                    <Badge variant="warn" dot>
                      未保存 {dirtySummary.dirtyCount} 项
                    </Badge>
                  )}
                </div>
              </div>
              <SheetTitle className="truncate">{effectiveEntity.name}</SheetTitle>
              <SheetDescription>
                脱敏掩码 <code className="font-mono text-foreground">{effectiveEntity.keyMask}</code> ·
                乐观锁版本校验保护并发写入安全。
              </SheetDescription>
            </SheetHeader>

            {/* 412 CONFLICT_STALE_VERSION 页内冲突对比提示条 */}
            {showConflictBanner && conflictSummary && (
              <div
                role="alert"
                data-testid="stale-version-conflict-banner"
                className="flex flex-col gap-3 rounded-lg bg-warn-soft p-3.5 text-xs text-ink-2"
              >
                <div className="flex items-start gap-2.5">
                  <TriangleAlertIcon
                    className="mt-0.5 size-4 shrink-0 text-warn"
                    aria-hidden="true"
                  />
                  <div className="min-w-0 flex-1">
                    <p className="font-semibold text-warn">
                      检测到乐观锁版本冲突 (412 CONFLICT_STALE_VERSION)
                    </p>
                    <p className="mt-0.5 text-ink-2">
                      服务端配置已更新至{" "}
                      <span className="font-mono font-medium text-foreground">
                        v{conflictSummary.latestVersion}
                      </span>
                      （当前编辑基于{" "}
                      <span className="font-mono">v{conflictSummary.baseVersion}</span>
                      ），您的本地草稿已完整保留。
                    </p>
                  </div>
                </div>

                {conflictSummary.items.length > 0 && (
                  <dl className="grid gap-1.5 rounded-md bg-card p-2.5 text-xs shadow-card">
                    {conflictSummary.items.map((item) => (
                      <div
                        key={item.field}
                        className="grid grid-cols-[4.75rem_minmax(0,1fr)] items-baseline gap-2"
                      >
                        <dt className="font-medium text-muted-foreground">{item.label}</dt>
                        <dd className="min-w-0 break-words text-foreground">
                          <span className="text-muted-foreground">服务端最新：</span>
                          <span className="font-mono font-medium">{item.serverValue}</span>
                          <span className="mx-1.5 text-muted-foreground">·</span>
                          <span className="text-muted-foreground">当前草稿：</span>
                          <span className="font-mono">{item.draftValue}</span>
                        </dd>
                      </div>
                    ))}
                  </dl>
                )}

                <div className="flex flex-wrap items-center justify-end gap-2">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    loading={isReloadingLatest}
                    disabled={isBusy}
                    onClick={() => void handleReloadLatest()}
                  >
                    <RefreshCwIcon className="size-3.5" />
                    <span>加载最新值</span>
                  </Button>
                  <Button
                    type="button"
                    variant="primary"
                    size="sm"
                    loading={isForcingOverwrite}
                    disabled={isBusy}
                    onClick={() => void handleForceOverwrite()}
                  >
                    <span>以最新版本号强制覆盖</span>
                  </Button>
                </div>
              </div>
            )}

            {submitError && (
              <div
                role="alert"
                className="rounded-lg bg-err-soft px-3.5 py-2.5 text-xs font-medium text-err"
              >
                {submitError}
              </div>
            )}

            <div className="flex flex-col gap-4">
              {/* 1. 名称 */}
              <div className="flex flex-col gap-1.5">
                <div className="inline-flex items-center gap-1.5">
                  <Label htmlFor="edit-key-name">子密钥备注名称</Label>
                  <DirtyFieldDot visible={dirtySummary.dirtyFields.has("name")} />
                </div>
                <Input
                  id="edit-key-name"
                  value={currentDraft.name}
                  onChange={(e) => {
                    form.setValue("name", e.target.value, { shouldDirty: true });
                    if (nameError) setNameError(null);
                  }}
                  aria-invalid={Boolean(nameError) || undefined}
                  aria-describedby={nameError ? "edit-key-name-err" : undefined}
                  disabled={isBusy}
                />
                {nameError && (
                  <span id="edit-key-name-err" className="text-xs text-err">
                    {nameError}
                  </span>
                )}
              </div>

              {/* 2. 启用状态 */}
              <div className="flex items-center justify-between gap-3 rounded-lg bg-sunken p-3.5">
                <div className="min-w-0">
                  <div className="inline-flex items-center gap-1.5">
                    <Label htmlFor="edit-key-enabled" className="text-foreground">
                      允许网关数据面调用
                    </Label>
                    <DirtyFieldDot visible={dirtySummary.dirtyFields.has("enabled")} />
                  </div>
                  <p className="text-xs text-muted-foreground">
                    停用后携带该密钥的请求立即返回 401 invalid_api_key
                  </p>
                </div>
                <Switch
                  id="edit-key-enabled"
                  checked={currentDraft.enabled}
                  onCheckedChange={(checked) =>
                    form.setValue("enabled", checked, { shouldDirty: true })
                  }
                  disabled={isBusy}
                />
              </div>

              {/* 3. RPM 速率限制（NumericDraftInput 半输入草稿） */}
              <div className="flex flex-col gap-1.5">
                <div className="inline-flex items-center gap-1.5">
                  <Label htmlFor="edit-key-rpm">RPM 速率限制 (1–10000)</Label>
                  <DirtyFieldDot visible={dirtySummary.dirtyFields.has("rpmLimit")} />
                </div>
                <NumericDraftInput
                  key={`edit-rpm-${effectiveEntity.id}-${draftResetEpoch}`}
                  ref={rpmDraftRef}
                  id="edit-key-rpm"
                  value={currentDraft.rpmLimit}
                  min={1}
                  max={10_000}
                  integer
                  onDraftChange={(_raw, dirty) => setRpmDraftDirty(dirty)}
                  onCommit={(next) => form.setValue("rpmLimit", next, { shouldDirty: true })}
                  disabled={isBusy}
                />
                <span className="text-xs text-muted-foreground">
                  支持全选清空重新键入，失焦或提交时自动钳制至 1–10000
                </span>
              </div>

              {/* 4. 配额上限 USD（NumericDraftInput 半输入草稿） */}
              <div className="flex flex-col gap-3 rounded-lg bg-sunken p-3.5">
                <div className="flex items-center justify-between gap-3">
                  <div className="min-w-0">
                    <div className="inline-flex items-center gap-1.5">
                      <Label htmlFor="edit-key-quota-switch" className="text-foreground">
                        独立配额上限 (USD)
                      </Label>
                      <DirtyFieldDot visible={dirtySummary.dirtyFields.has("quotaLimit")} />
                    </div>
                    <p className="text-xs text-muted-foreground tabular-nums">
                      当前累计已消耗：{formatNanoUsd(effectiveEntity.quotaUsedNanoUsd)}
                    </p>
                  </div>
                  <Switch
                    id="edit-key-quota-switch"
                    checked={currentDraft.hasQuotaLimit}
                    onCheckedChange={(checked) =>
                      form.setValue("hasQuotaLimit", checked, { shouldDirty: true })
                    }
                    disabled={isBusy}
                  />
                </div>

                {currentDraft.hasQuotaLimit && (
                  <div className="flex flex-col gap-1.5 pt-1">
                    <Label htmlFor="edit-key-quota-usd">配额上限金额 (USD)</Label>
                    <NumericDraftInput
                      key={`edit-quota-${effectiveEntity.id}-${draftResetEpoch}`}
                      ref={quotaDraftRef}
                      id="edit-key-quota-usd"
                      value={currentDraft.quotaLimitUsd}
                      min={0}
                      max={1_000_000}
                      integer={false}
                      onDraftChange={(_raw, dirty) => setQuotaDraftDirty(dirty)}
                      onCommit={(next) =>
                        form.setValue("quotaLimitUsd", next, { shouldDirty: true })
                      }
                      disabled={isBusy}
                    />
                    <span className="text-xs text-muted-foreground tabular-nums">
                      对应定点限额：{formatNanoUsd(usdNumberToNano(currentDraft.quotaLimitUsd))}
                    </span>
                  </div>
                )}
              </div>

              {/* 5. 模型白名单 */}
              <div className="flex flex-col gap-2">
                <div className="flex items-center justify-between gap-2">
                  <div className="inline-flex items-center gap-1.5">
                    <Label>模型白名单</Label>
                    <DirtyFieldDot visible={dirtySummary.dirtyFields.has("allowedModels")} />
                  </div>
                  {currentDraft.allowedModels.length > 0 ? (
                    <button
                      type="button"
                      disabled={isBusy}
                      onClick={() =>
                        form.setValue("allowedModels", [], { shouldDirty: true })
                      }
                      className="text-xs font-medium text-brand hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                    >
                      清空限制
                    </button>
                  ) : (
                    <Badge variant="neutral">允许全部模型</Badge>
                  )}
                </div>

                <div
                  role="group"
                  aria-label="编辑模型白名单"
                  className="flex flex-wrap gap-1.5 rounded-lg bg-sunken p-3"
                >
                  {modelChoices.map((model) => {
                    const active = currentDraft.allowedModels.includes(model.modelId);
                    return (
                      <button
                        key={model.modelId}
                        type="button"
                        aria-pressed={active}
                        disabled={isBusy}
                        onClick={() => toggleAllowedModel(model.modelId)}
                        className={
                          active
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

              {/* 6. 过期时间 */}
              <div className="flex flex-col gap-1.5">
                <div className="flex items-center justify-between gap-2">
                  <div className="inline-flex items-center gap-1.5">
                    <Label htmlFor="edit-key-expires">到期时间</Label>
                    <DirtyFieldDot visible={dirtySummary.dirtyFields.has("expiresAt")} />
                  </div>
                  {currentDraft.expiresAtInput && (
                    <button
                      type="button"
                      disabled={isBusy}
                      onClick={() =>
                        form.setValue("expiresAtInput", "", { shouldDirty: true })
                      }
                      className="text-xs font-medium text-brand hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                    >
                      设为永不过期
                    </button>
                  )}
                </div>
                <Input
                  id="edit-key-expires"
                  type="datetime-local"
                  value={currentDraft.expiresAtInput}
                  onChange={(e) =>
                    form.setValue("expiresAtInput", e.target.value, { shouldDirty: true })
                  }
                  disabled={isBusy}
                  className="font-mono text-xs"
                />
                <span className="text-xs text-muted-foreground">
                  留空表示永不过期
                </span>
              </div>
            </div>

            {/* (c) 脏表单三联反馈之 3：底部安心栏 + 还原 + 保存（无改动时键盘可达提示 + 移动端可见提示） */}
            <SheetFooter className="flex-col items-stretch gap-3 sm:flex-col sm:justify-start">
              <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                <span>后台刷新不会覆盖正在编辑的值</span>
                {!dirtySummary.isDirty && <span>{disabledSaveReason}</span>}
              </div>

              <div className="flex items-center justify-end gap-2">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={!dirtySummary.isDirty || isBusy}
                  onClick={handleRevertDraft}
                >
                  <RotateCcwIcon className="size-3.5" />
                  <span>还原</span>
                </Button>

                {!dirtySummary.isDirty && !isBusy ? (
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <span
                        tabIndex={0}
                        className="inline-flex rounded-md outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                      >
                        <Button
                          type="submit"
                          variant="primary"
                          size="sm"
                          disabled
                          aria-label={`保存配置：${disabledSaveReason}`}
                        >
                          <SaveIcon className="size-3.5" />
                          <span>保存配置</span>
                        </Button>
                      </span>
                    </TooltipTrigger>
                    <TooltipContent>{`保存配置：${disabledSaveReason}`}</TooltipContent>
                  </Tooltip>
                ) : (
                  <Button
                    type="submit"
                    variant="primary"
                    size="sm"
                    loading={updateMutation.isPending && !isForcingOverwrite}
                    disabled={saveDisabled}
                  >
                    <SaveIcon className="size-3.5" />
                    <span>保存配置</span>
                  </Button>
                )}
              </div>
            </SheetFooter>
          </form>
        ) : null}
      </SheetContent>
    </Sheet>
  );
}
