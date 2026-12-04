import { useQueryClient } from "@tanstack/react-query";
import {
  ActivityIcon,
  CheckIcon,
  CopyIcon,
  RefreshCwIcon,
  ShieldAlertIcon,
  Trash2Icon,
  TriangleAlertIcon,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Controller, useForm, useWatch } from "react-hook-form";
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
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input, type NumericDraftHandle, NumericDraftInput } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { ApiClientError } from "@/shared/api";
import { copyText, formatLatencyMs } from "@/shared/format";
import { queryKeys } from "@/shared/queryKeys";
import type {
  ChannelDto,
  ChannelProtocol,
  ListChannelsResponse,
  TestChannelResponse,
} from "@/shared/types";

import { ChannelKeyPoolSection } from "./ChannelKeyPoolSection";
import {
  countDirtyFields,
  formatPriorityCode,
  parseModelMapText,
  serializeModelMapText,
  shouldWarnMissingOpenAiV1Path,
} from "./model";
import {
  deleteAdminChannel,
  fetchAdminChannels,
  formatApiErrorMessage,
  testAdminChannel,
  updateAdminChannel,
} from "./queries";

export interface ChannelDetailSheetProps {
  open: boolean;
  selectedChannelId: string | null;
  channels: readonly ChannelDto[];
  onOpenChange: (open: boolean) => void;
}

interface ChannelFormValues {
  name: string;
  baseUrl: string;
  upstreamProtocol: ChannelProtocol;
  useOutboundProxy: boolean;
  priority: number;
  weight: number;
  timeoutMs: number;
  enabled: boolean;
  injectIncludeUsage: boolean;
  modelMapText: string;
}

function toFormValues(channel: ChannelDto): ChannelFormValues {
  return {
    name: channel.name,
    baseUrl: channel.baseUrl,
    upstreamProtocol: channel.upstreamProtocol,
    useOutboundProxy: channel.useOutboundProxy,
    priority: channel.priority,
    weight: channel.weight,
    timeoutMs: channel.timeoutMs,
    enabled: channel.enabled,
    injectIncludeUsage: channel.injectIncludeUsage,
    modelMapText: serializeModelMapText(channel.modelMap),
  };
}

function DirtyDot({ dirty }: { dirty: boolean }) {
  if (!dirty) return null;
  return (
    <>
      <span aria-hidden="true" className="size-1.5 bg-sun-3" />
      <span className="sr-only">（已修改）</span>
    </>
  );
}

export function ChannelDetailSheet({
  open,
  selectedChannelId,
  channels,
  onOpenChange,
}: ChannelDetailSheetProps) {
  const queryClient = useQueryClient();

  const liveChannel = selectedChannelId
    ? channels.find((c) => c.id === selectedChannelId) ?? null
    : null;

  // L1 浮层退场保活快照：无论关闭抽屉还是删除实体，200ms 滑出退场动画期间始终保留实体内容不闪空
  const [retainedChannel, setRetainedChannel] = useState<ChannelDto | null>(liveChannel);
  if (liveChannel && liveChannel !== retainedChannel) {
    setRetainedChannel(liveChannel);
  }

  const displayChannel = liveChannel ?? retainedChannel;

  // 若打开期间目标渠道已被外部删除，自动触发优雅收起（退场期间仍渲染 retainedChannel）
  useEffect(() => {
    if (open && selectedChannelId && !liveChannel) {
      onOpenChange(false);
    }
  }, [open, selectedChannelId, liveChannel, onOpenChange]);

  const form = useForm<ChannelFormValues>({
    defaultValues: displayChannel
      ? toFormValues(displayChannel)
      : {
          name: "",
          baseUrl: "",
          upstreamProtocol: "openai",
          useOutboundProxy: true,
          priority: 1,
          weight: 100,
          timeoutMs: 30_000,
          enabled: true,
          injectIncludeUsage: true,
          modelMapText: "",
        },
  });

  const {
    register,
    control,
    reset,
    getValues,
    setError,
    clearErrors,
    formState: { isDirty, dirtyFields, errors },
  } = form;

  const [baselineChannel, setBaselineChannel] = useState<ChannelDto | null>(displayChannel);
  const [prevSessionSig, setPrevSessionSig] = useState("");
  const [conflictNotice, setConflictNotice] = useState<string | null>(null);
  const [ssrfBlockedError, setSsrfBlockedError] = useState<string | null>(null);
  const [isSaving, setIsSaving] = useState(false);
  const [isOverwriting, setIsOverwriting] = useState(false);
  const [isReloadingLatest, setIsReloadingLatest] = useState(false);
  const [numericResetSeed, setNumericResetSeed] = useState(0);
  const [priorityDraftDirty, setPriorityDraftDirty] = useState(false);
  const [weightDraftDirty, setWeightDraftDirty] = useState(false);
  const [timeoutDraftDirty, setTimeoutDraftDirty] = useState(false);

  // 删除整个渠道确认框（独立退场保活）
  const [deleteChannelOpen, setDeleteChannelOpen] = useState(false);
  const [isDeletingChannel, setIsDeletingChannel] = useState(false);

  // 一键连通性探测与发现模型复制反馈
  const [isTestingChannel, setIsTestingChannel] = useState(false);
  const [probeResult, setProbeResult] = useState<TestChannelResponse | null>(null);
  const [copiedModelId, setCopiedModelId] = useState<string | null>(null);
  const copyModelTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyModelTimerRef.current !== null) {
        window.clearTimeout(copyModelTimerRef.current);
      }
    };
  }, []);

  const watchedProtocol = useWatch({ control, name: "upstreamProtocol" }) ?? "openai";
  const watchedBaseUrl = useWatch({ control, name: "baseUrl" }) ?? "";

  const priorityRef = useRef<NumericDraftHandle>(null);
  const weightRef = useRef<NumericDraftHandle>(null);
  const timeoutRef = useRef<NumericDraftHandle>(null);

  const hasNumericDraft = priorityDraftDirty || weightDraftDirty || timeoutDraftDirty;
  const effectiveIsDirty = isDirty || hasNumericDraft;

  // L1/L2 生命周期与轮询守卫（渲染期同步快照，零 useEffect 内同步 setState 级联渲染）：
  // 1. 打开抽屉（false -> true）或切换目标渠道 ID -> 初始化干净基线并擦除前次残余草稿/错误/号池私钥草稿；
  // 2. 同一渠道后台轮询到达新版本 -> 仅在 !effectiveIsDirty 时静默对齐，否则保留草稿并亮起冲突提示条！
  const currentSessionSig =
    open && selectedChannelId ? `open:${selectedChannelId}` : `closed:${selectedChannelId ?? ""}`;
  if (currentSessionSig !== prevSessionSig) {
    setPrevSessionSig(currentSessionSig);
    if (open && liveChannel) {
      setBaselineChannel(liveChannel);
      setConflictNotice(null);
      setSsrfBlockedError(null);
      setProbeResult(null);
      setPriorityDraftDirty(false);
      setWeightDraftDirty(false);
      setTimeoutDraftDirty(false);
      setNumericResetSeed((s) => s + 1);
    }
  } else if (
    open &&
    liveChannel &&
    baselineChannel &&
    liveChannel.id === baselineChannel.id &&
    liveChannel.version !== baselineChannel.version &&
    !effectiveIsDirty &&
    !conflictNotice
  ) {
    setBaselineChannel(liveChannel);
    setConflictNotice(null);
    setSsrfBlockedError(null);
    setPriorityDraftDirty(false);
    setWeightDraftDirty(false);
    setTimeoutDraftDirty(false);
    setNumericResetSeed((s) => s + 1);
  }

  const baselineResetKey = baselineChannel
    ? `${baselineChannel.id}:${baselineChannel.version}:${numericResetSeed}`
    : "";
  useEffect(() => {
    if (open && baselineChannel) {
      reset(toFormValues(baselineChannel));
    }
  }, [open, baselineResetKey, baselineChannel, reset]);

  const baseline = baselineChannel
    ? { id: baselineChannel.id, version: baselineChannel.version }
    : null;
  const hasVersionDrift = Boolean(
    effectiveIsDirty &&
      liveChannel &&
      baseline &&
      liveChannel.id === baseline.id &&
      liveChannel.version !== baseline.version,
  );
  const showConflictBanner = Boolean(conflictNotice) || hasVersionDrift;
  const dirtyCount = Math.max(effectiveIsDirty ? 1 : 0, countDirtyFields(dirtyFields));

  const validateAndBuildPayload = () => {
    const committedPriority = priorityRef.current?.commitDraft();
    const committedWeight = weightRef.current?.commitDraft();
    const committedTimeout = timeoutRef.current?.commitDraft();
    clearErrors();
    setSsrfBlockedError(null);

    const current = getValues();
    const trimmedName = current.name.trim();
    const trimmedUrl = current.baseUrl.trim();
    let valid = true;

    if (!trimmedName) {
      setError("name", { type: "manual", message: "渠道名称不能为空" });
      valid = false;
    }
    if (!trimmedUrl) {
      setError("baseUrl", { type: "manual", message: "上游 Base URL 不能为空" });
      valid = false;
    }

    const parsedMap = parseModelMapText(current.modelMapText);
    if (!parsedMap.ok) {
      setError("modelMapText", { type: "manual", message: parsedMap.error });
      valid = false;
    }

    if (!valid || !parsedMap.ok) {
      return null;
    }

    return {
      name: trimmedName,
      baseUrl: trimmedUrl,
      upstreamProtocol: current.upstreamProtocol,
      useOutboundProxy: current.useOutboundProxy,
      priority: committedPriority ?? current.priority,
      weight: committedWeight ?? current.weight,
      timeoutMs: committedTimeout ?? current.timeoutMs,
      enabled: current.enabled,
      injectIncludeUsage: current.injectIncludeUsage,
      modelMap: parsedMap.value,
    };
  };

  const applySavedChannel = (saved: ChannelDto, serverNowMs: number) => {
    queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, (old) =>
      old
        ? {
            serverNowMs,
            channels: old.channels.map((ch) => (ch.id === saved.id ? saved : ch)),
          }
        : old,
    );
    void queryClient.invalidateQueries({ queryKey: queryKeys.adminChannels });
    void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });

    reset(toFormValues(saved));
    setBaselineChannel(saved);
    setConflictNotice(null);
    setSsrfBlockedError(null);
    setPriorityDraftDirty(false);
    setWeightDraftDirty(false);
    setTimeoutDraftDirty(false);
    setNumericResetSeed((s) => s + 1);
  };

  const handleSaveError = (err: unknown) => {
    if (err instanceof ApiClientError) {
      if (err.status === 412 || err.code === "CONFLICT_STALE_VERSION") {
        setConflictNotice(err.message || "渠道配置已被其他会话更新，请比对后选择处理方式");
        void queryClient.invalidateQueries({ queryKey: queryKeys.adminChannels });
        return;
      }
      if (err.code === "SSRF_BLOCKED" || err.fields?.["baseUrl"]) {
        const reason = err.fields?.["baseUrl"] ?? err.message;
        const msg = err.code === "SSRF_BLOCKED" ? `SSRF_BLOCKED：${reason}` : reason;
        setSsrfBlockedError(msg);
        setError("baseUrl", { type: "server", message: msg });
        return;
      }
    }
    toast.error(formatApiErrorMessage(err, "保存渠道配置失败"));
  };

  const handleSave = async (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (!displayChannel || isSaving || isOverwriting) return;

    const payload = validateAndBuildPayload();
    if (!payload) return;

    const expectedVersion = baseline?.version ?? displayChannel.version;
    setIsSaving(true);
    try {
      const res = await updateAdminChannel(displayChannel.id, {
        expectedVersion,
        ...payload,
      });
      applySavedChannel(res.channel, res.serverNowMs);
      toast.success(`已保存渠道「${res.channel.name}」（版本 v${res.channel.version}）`);
    } catch (err) {
      handleSaveError(err);
    } finally {
      setIsSaving(false);
    }
  };

  const handleReloadLatest = async () => {
    if (!displayChannel || isReloadingLatest) return;
    setIsReloadingLatest(true);
    try {
      const freshList = await fetchAdminChannels();
      queryClient.setQueryData(queryKeys.adminChannels, freshList);
      const fresh = freshList.channels.find((c) => c.id === displayChannel.id) ?? liveChannel;
      if (fresh) {
        reset(toFormValues(fresh));
        setBaselineChannel(fresh);
        setConflictNotice(null);
        setSsrfBlockedError(null);
        setPriorityDraftDirty(false);
        setWeightDraftDirty(false);
        setTimeoutDraftDirty(false);
        setNumericResetSeed((s) => s + 1);
        toast.info(`已加载服务端最新版本 v${fresh.version}`);
      }
    } catch (err) {
      toast.error(formatApiErrorMessage(err, "拉取最新渠道配置失败"));
    } finally {
      setIsReloadingLatest(false);
    }
  };

  const handleForceOverwrite = async () => {
    if (!displayChannel || isOverwriting || isSaving) return;
    const payload = validateAndBuildPayload();
    if (!payload) return;

    setIsOverwriting(true);
    try {
      let latestVersion = liveChannel?.version ?? displayChannel.version;
      if (baseline && latestVersion === baseline.version) {
        const freshList = await fetchAdminChannels();
        queryClient.setQueryData(queryKeys.adminChannels, freshList);
        const fresh = freshList.channels.find((c) => c.id === displayChannel.id);
        if (fresh) {
          latestVersion = fresh.version;
        }
      }

      const res = await updateAdminChannel(displayChannel.id, {
        expectedVersion: latestVersion,
        ...payload,
      });
      applySavedChannel(res.channel, res.serverNowMs);
      toast.success(`已强制覆盖保存「${res.channel.name}」（版本 v${res.channel.version}）`);
    } catch (err) {
      handleSaveError(err);
    } finally {
      setIsOverwriting(false);
    }
  };

  const handleResetDraft = () => {
    const target = liveChannel ?? displayChannel;
    if (!target) return;
    reset(toFormValues(target));
    setBaselineChannel(target);
    setConflictNotice(null);
    setSsrfBlockedError(null);
    setPriorityDraftDirty(false);
    setWeightDraftDirty(false);
    setTimeoutDraftDirty(false);
    clearErrors();
    setNumericResetSeed((s) => s + 1);
    toast.info("已还原未保存的表单修改");
  };

  const handleConfirmDeleteChannel = async () => {
    if (!displayChannel || isDeletingChannel) return;
    setIsDeletingChannel(true);
    try {
      await deleteAdminChannel(displayChannel.id);
      queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, (old) =>
        old
          ? {
              ...old,
              channels: old.channels.filter((ch) => ch.id !== displayChannel.id),
            }
          : old,
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminChannels });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });

      setDeleteChannelOpen(false);
      onOpenChange(false);
      toast.success(`已删除上游渠道「${displayChannel.name}」`);
    } catch (err) {
      toast.error(formatApiErrorMessage(err, "删除上游渠道失败"));
    } finally {
      setIsDeletingChannel(false);
    }
  };

  const handleTestConnectivity = async () => {
    if (!displayChannel || isTestingChannel) return;
    setIsTestingChannel(true);
    try {
      const res = await testAdminChannel(displayChannel.id);
      setProbeResult(res);
      if (res.ok) {
        toast.success(`渠道「${displayChannel.name}」连通性正常`, {
          description: `HTTP ${res.statusCode ?? 200} · 耗时 ${formatLatencyMs(res.latencyMs)}`,
        });
      } else {
        toast.warning(`渠道「${displayChannel.name}」探测返回异常`, {
          description: res.message,
        });
      }
    } catch (err) {
      toast.error(formatApiErrorMessage(err, "渠道连通性探测请求失败"));
    } finally {
      setIsTestingChannel(false);
    }
  };

  const handleCopyDiscoveredModel = async (modelId: string) => {
    const ok = await copyText(modelId);
    if (ok) {
      setCopiedModelId(modelId);
      toast.success(`已复制模型 ID「${modelId}」`);
      if (copyModelTimerRef.current !== null) {
        window.clearTimeout(copyModelTimerRef.current);
      }
      copyModelTimerRef.current = window.setTimeout(() => {
        copyModelTimerRef.current = null;
        setCopiedModelId((curr) => (curr === modelId ? null : curr));
      }, 1600);
    } else {
      toast.error("复制模型 ID 失败");
    }
  };

  const hasEnabledProbeKey = Boolean(displayChannel?.keys.some((k) => k.enabled));
  const isSheetLocked = isSaving || isOverwriting || isDeletingChannel;

  return (
    <>
      <Sheet
        open={open}
        onOpenChange={(next) => {
          if (!isSheetLocked) onOpenChange(next);
        }}
      >
        <SheetContent
          side="right"
          lockClose={isSheetLocked}
          data-testid="channel-detail-sheet"
          className="sm:max-w-xl"
        >
          {displayChannel && (
            <>
              <SheetHeader>
                <div className="flex flex-wrap items-center gap-2">
                  <span className="eyebrow">CHANNEL GOVERNANCE</span>
                  <Badge variant={displayChannel.priority === 1 ? "solid" : "outline"} pixel>
                    {formatPriorityCode(displayChannel.priority)}
                  </Badge>
                  <Badge variant="outline">
                    {displayChannel.upstreamProtocol === "anthropic" ? "Anthropic" : "OpenAI"}
                  </Badge>
                  <Badge variant="neutral" pixel>
                    {`V${baseline?.version ?? displayChannel.version}`}
                  </Badge>
                  {/* L2 脏表单三联反馈 (a)：头部警告语义徽标 */}
                  {effectiveIsDirty && (
                    <Badge variant="warn" aria-live="polite" dot>
                      未保存 {dirtyCount} 项
                    </Badge>
                  )}
                </div>
                <SheetTitle>{displayChannel.name}</SheetTitle>
                <SheetDescription>
                  编辑上游端点、接口协议、路由权重与模型映射，支持一键测活发现模型。
                </SheetDescription>
              </SheetHeader>

              {/* 顶部一键连通性探测与上游模型发现操作区 */}
              <div className="flex flex-col gap-2.5 rounded-lg bg-sunken p-3.5 text-xs">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="min-w-0">
                    <span className="font-medium text-foreground">上游连通性与模型探测</span>
                    <p className="text-muted-foreground">
                      使用已保存端点与首把启用密钥请求模型列表，不触发冷却退避计数。
                    </p>
                  </div>
                  {hasEnabledProbeKey ? (
                    <Button
                      type="button"
                      variant="outline"
                      size="xs"
                      loading={isTestingChannel}
                      onClick={() => void handleTestConnectivity()}
                    >
                      <ActivityIcon className="size-3" />
                      <span>{isTestingChannel ? "正在探测…" : "测试连通性"}</span>
                    </Button>
                  ) : (
                    <Tooltip>
                      <TooltipTrigger asChild>
                        <span
                          tabIndex={0}
                          className="inline-flex rounded-md outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                        >
                          <Button
                            type="button"
                            variant="outline"
                            size="xs"
                            disabled
                            aria-label="测试连通性：请先在下方号池添加至少一把启用中的密钥"
                          >
                            <ActivityIcon className="size-3" />
                            <span>测试连通性</span>
                          </Button>
                        </span>
                      </TooltipTrigger>
                      <TooltipContent>请先在下方号池添加至少一把启用中的密钥</TooltipContent>
                    </Tooltip>
                  )}
                </div>

                {probeResult && (
                  <div
                    data-testid="channel-probe-result"
                    className="flex flex-col gap-2 rounded-md bg-card p-3"
                  >
                    <div className="flex flex-wrap items-center gap-2">
                      <Badge variant={probeResult.ok ? "ok" : "err"} dot>
                        {probeResult.ok ? "连通正常" : "探测异常"}
                      </Badge>
                      <Badge variant="neutral" className="font-mono tabular-nums">
                        {probeResult.statusCode !== null ? `HTTP ${probeResult.statusCode}` : "无响应码"}
                      </Badge>
                      <span className="font-mono tabular-nums text-muted-foreground">
                        耗时 {formatLatencyMs(probeResult.latencyMs)} · 密钥 {probeResult.testedKeyMask}
                      </span>
                    </div>
                    <p className={probeResult.ok ? "text-ink-2" : "font-medium text-err"}>
                      {probeResult.message}
                    </p>

                    {probeResult.discoveredModels.length > 0 && (
                      <div className="flex flex-col gap-1.5 border-t pt-2">
                        <span className="text-muted-foreground">
                          发现上游模型（点击一键复制模型 ID）：
                        </span>
                        <div className="flex max-h-28 flex-wrap gap-1.5 overflow-y-auto">
                          {probeResult.discoveredModels.map((modelId) => {
                            const isCopied = copiedModelId === modelId;
                            return (
                              <button
                                key={modelId}
                                type="button"
                                aria-label={`复制模型 ID ${modelId}`}
                                onClick={() => void handleCopyDiscoveredModel(modelId)}
                                className="inline-flex items-center gap-1 rounded-sm bg-sunken px-2 py-0.5 font-mono text-xs text-foreground transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring"
                              >
                                <span>{modelId}</span>
                                {isCopied ? (
                                  <CheckIcon className="size-3 text-ok" aria-hidden="true" />
                                ) : (
                                  <CopyIcon className="size-3 text-muted-foreground" aria-hidden="true" />
                                )}
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    )}
                  </div>
                )}
              </div>

              {/* L2 412 CONFLICT_STALE_VERSION 页内非阻塞冲突提示条 */}
              {showConflictBanner && (
                <div
                  role="alert"
                  className="flex flex-col gap-2.5 rounded-lg bg-warn-soft p-3.5 text-xs"
                >
                  <div className="flex items-start gap-2">
                    <TriangleAlertIcon className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden="true" />
                    <div className="min-w-0 flex-1">
                      <p className="font-semibold text-warn">
                        检测到乐观锁版本冲突 (412 CONFLICT_STALE_VERSION)
                      </p>
                      <p className="mt-0.5 text-ink-2">
                        {conflictNotice ??
                          `该渠道已被其他会话更新至 v${liveChannel?.version ?? displayChannel.version}，当前编辑草稿已完整保留。`}
                      </p>
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center justify-end gap-2">
                    <Button
                      type="button"
                      variant="outline"
                      size="xs"
                      loading={isReloadingLatest}
                      disabled={isOverwriting}
                      onClick={() => void handleReloadLatest()}
                    >
                      <RefreshCwIcon className="size-3" />
                      <span>加载最新值</span>
                    </Button>
                    <Button
                      type="button"
                      variant="primary"
                      size="xs"
                      loading={isOverwriting}
                      disabled={isReloadingLatest}
                      onClick={() => void handleForceOverwrite()}
                    >
                      强制覆盖
                    </Button>
                  </div>
                </div>
              )}

              {/* 渠道基础配置表单 */}
              <form onSubmit={(e) => void handleSave(e)} className="flex flex-col gap-4">
                <div className="grid gap-3.5 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5 sm:col-span-2">
                    <Label htmlFor="sheet-ch-name">
                      渠道名称
                      <DirtyDot dirty={Boolean(dirtyFields.name)} />
                    </Label>
                    <Input
                      id="sheet-ch-name"
                      {...register("name")}
                      aria-invalid={Boolean(errors.name)}
                      aria-describedby={errors.name ? "sheet-ch-name-err" : undefined}
                      disabled={isSaving || isOverwriting}
                    />
                    {errors.name?.message && (
                      <p id="sheet-ch-name-err" role="alert" className="text-xs text-err">
                        {errors.name.message}
                      </p>
                    )}
                  </div>

                  <div className="flex flex-col gap-1.5 sm:col-span-2">
                    <Label>
                      接口协议
                      <DirtyDot dirty={Boolean(dirtyFields.upstreamProtocol)} />
                    </Label>
                    <Controller
                      control={control}
                      name="upstreamProtocol"
                      render={({ field }) => (
                        <ToggleGroup
                          type="single"
                          size="sm"
                          aria-label="接口协议"
                          value={field.value}
                          onValueChange={(val) => {
                            if (val === "openai" || val === "anthropic") {
                              field.onChange(val);
                            }
                          }}
                          className="w-full"
                        >
                          <ToggleGroupItem
                            value="openai"
                            disabled={isSaving || isOverwriting}
                            className="flex-1"
                          >
                            OpenAI 兼容
                          </ToggleGroupItem>
                          <ToggleGroupItem
                            value="anthropic"
                            disabled={isSaving || isOverwriting}
                            className="flex-1"
                          >
                            Anthropic 原生
                          </ToggleGroupItem>
                        </ToggleGroup>
                      )}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5 sm:col-span-2">
                    <Label htmlFor="sheet-ch-baseurl">
                      上游 Base URL
                      <DirtyDot dirty={Boolean(dirtyFields.baseUrl)} />
                    </Label>
                    <Input
                      id="sheet-ch-baseurl"
                      {...register("baseUrl", {
                        onChange: () => {
                          if (ssrfBlockedError) setSsrfBlockedError(null);
                          if (errors.baseUrl) clearErrors("baseUrl");
                        },
                      })}
                      spellCheck={false}
                      autoComplete="off"
                      className="font-mono"
                      aria-invalid={Boolean(errors.baseUrl || ssrfBlockedError)}
                      aria-describedby={
                        errors.baseUrl || ssrfBlockedError
                          ? "sheet-ch-baseurl-err"
                          : "sheet-ch-baseurl-hint"
                      }
                      disabled={isSaving || isOverwriting}
                    />
                    {errors.baseUrl?.message || ssrfBlockedError ? (
                      <div
                        id="sheet-ch-baseurl-err"
                        role="alert"
                        className="flex items-start gap-2 rounded-md bg-err-soft px-3 py-2 text-xs text-err"
                      >
                        <ShieldAlertIcon className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
                        <span>
                          {ssrfBlockedError ?? errors.baseUrl?.message}
                          （当前草稿已保留，请修正为合规公网地址）
                        </span>
                      </div>
                    ) : shouldWarnMissingOpenAiV1Path(watchedProtocol, watchedBaseUrl) ? (
                      <span id="sheet-ch-baseurl-hint" className="text-xs font-medium text-warn">
                        常见 OpenAI 兼容端点需带 /v1（如 https://api.openai.com/v1）
                      </span>
                    ) : (
                      <span id="sheet-ch-baseurl-hint" className="text-xs text-muted-foreground">
                        受 SSRF 防护保护，默认拒绝 127.0.0.1、RFC1918 私网与 169.254.169.254。
                      </span>
                    )}
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <Label htmlFor="sheet-ch-priority">
                      优先级 (1=P1 主力)
                      <DirtyDot dirty={Boolean(dirtyFields.priority)} />
                    </Label>
                    <Controller
                      control={control}
                      name="priority"
                      render={({ field }) => (
                        <NumericDraftInput
                          key={`prio-${displayChannel.id}-${numericResetSeed}`}
                          ref={priorityRef}
                          id="sheet-ch-priority"
                          value={field.value}
                          min={1}
                          max={1_000}
                          onDraftChange={(_raw, dirty) => setPriorityDraftDirty(dirty)}
                          onCommit={(v) => field.onChange(v)}
                          disabled={isSaving || isOverwriting}
                        />
                      )}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <Label htmlFor="sheet-ch-weight">
                      权重 (1–1000)
                      <DirtyDot dirty={Boolean(dirtyFields.weight)} />
                    </Label>
                    <Controller
                      control={control}
                      name="weight"
                      render={({ field }) => (
                        <NumericDraftInput
                          key={`weight-${displayChannel.id}-${numericResetSeed}`}
                          ref={weightRef}
                          id="sheet-ch-weight"
                          value={field.value}
                          min={1}
                          max={1_000}
                          onDraftChange={(_raw, dirty) => setWeightDraftDirty(dirty)}
                          onCommit={(v) => field.onChange(v)}
                          disabled={isSaving || isOverwriting}
                        />
                      )}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <Label htmlFor="sheet-ch-timeout">
                      请求超时 (ms)
                      <DirtyDot dirty={Boolean(dirtyFields.timeoutMs)} />
                    </Label>
                    <Controller
                      control={control}
                      name="timeoutMs"
                      render={({ field }) => (
                        <NumericDraftInput
                          key={`timeout-${displayChannel.id}-${numericResetSeed}`}
                          ref={timeoutRef}
                          id="sheet-ch-timeout"
                          value={field.value}
                          min={1_000}
                          max={300_000}
                          onDraftChange={(_raw, dirty) => setTimeoutDraftDirty(dirty)}
                          onCommit={(v) => field.onChange(v)}
                          disabled={isSaving || isOverwriting}
                        />
                      )}
                    />
                  </div>

                  <div className="flex items-center justify-between gap-3 rounded-lg bg-sunken px-3.5 py-2.5">
                    <div className="min-w-0">
                      <Label htmlFor="sheet-ch-enabled" className="text-foreground">
                        启用该渠道调度
                        <DirtyDot dirty={Boolean(dirtyFields.enabled)} />
                      </Label>
                      <p className="text-xs text-muted-foreground">关闭后不参与数据面选路</p>
                    </div>
                    <Controller
                      control={control}
                      name="enabled"
                      render={({ field }) => (
                        <Switch
                          id="sheet-ch-enabled"
                          checked={field.value}
                          onCheckedChange={(checked) => field.onChange(checked)}
                          disabled={isSaving || isOverwriting}
                        />
                      )}
                    />
                  </div>

                  <div className="flex items-center justify-between gap-3 rounded-lg bg-sunken px-3.5 py-2.5 sm:col-span-2">
                    <div className="min-w-0">
                      <Label htmlFor="sheet-ch-outbound-proxy" className="text-foreground">
                        遵循系统出站代理
                        <DirtyDot dirty={Boolean(dirtyFields.useOutboundProxy)} />
                      </Label>
                      <p className="text-xs text-muted-foreground">
                        进程配置 PILOT_OUTBOUND_PROXY 时生效；国内直连渠道可关闭此项分流直连
                      </p>
                    </div>
                    <Controller
                      control={control}
                      name="useOutboundProxy"
                      render={({ field }) => (
                        <Switch
                          id="sheet-ch-outbound-proxy"
                          checked={field.value}
                          onCheckedChange={(checked) => field.onChange(checked)}
                          disabled={isSaving || isOverwriting}
                        />
                      )}
                    />
                  </div>

                  <div className="flex items-center justify-between gap-3 rounded-lg bg-sunken px-3.5 py-2.5 sm:col-span-2">
                    <div className="min-w-0">
                      <Label htmlFor="sheet-ch-include-usage" className="text-foreground">
                        流式自动注入 include_usage
                        <DirtyDot dirty={Boolean(dirtyFields.injectIncludeUsage)} />
                      </Label>
                      <p className="text-xs text-muted-foreground">
                        仅作用于 OpenAI Chat Completions 流式请求（Responses 与 Anthropic 原生自动忽略）
                      </p>
                    </div>
                    <Controller
                      control={control}
                      name="injectIncludeUsage"
                      render={({ field }) => (
                        <Switch
                          id="sheet-ch-include-usage"
                          checked={field.value}
                          onCheckedChange={(checked) => field.onChange(checked)}
                          disabled={isSaving || isOverwriting}
                        />
                      )}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5 sm:col-span-2">
                    <Label htmlFor="sheet-ch-modelmap">
                      模型映射表 (logical = upstream)
                      <DirtyDot dirty={Boolean(dirtyFields.modelMapText)} />
                    </Label>
                    <Textarea
                      id="sheet-ch-modelmap"
                      {...register("modelMapText", {
                        onChange: () => {
                          if (errors.modelMapText) clearErrors("modelMapText");
                        },
                      })}
                      placeholder={"gpt-6.2-astra = gpt-6.2-astra\nclaude-opus-5-5 = claude-opus-5-5"}
                      spellCheck={false}
                      className="min-h-24 font-mono text-sm"
                      aria-invalid={Boolean(errors.modelMapText)}
                      aria-describedby={
                        errors.modelMapText ? "sheet-ch-modelmap-err" : "sheet-ch-modelmap-hint"
                      }
                      disabled={isSaving || isOverwriting}
                    />
                    {errors.modelMapText?.message ? (
                      <p id="sheet-ch-modelmap-err" role="alert" className="text-xs text-err">
                        {errors.modelMapText.message}
                      </p>
                    ) : (
                      <span id="sheet-ch-modelmap-hint" className="text-xs text-muted-foreground">
                        每行一条「逻辑模型 = 上游模型」（或粘贴 JSON 对象）；留空代表原样透传。
                      </span>
                    )}
                  </div>
                </div>

                {/* L2 脏表单三联反馈 (c)：底部安心栏 + 还原 / 保存按钮 */}
                <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg bg-sunken px-3.5 py-2.5 text-xs text-muted-foreground">
                  <span>后台刷新不会覆盖正在编辑的值</span>
                  <div className="flex items-center gap-2">
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      disabled={!effectiveIsDirty || isSaving || isOverwriting}
                      onClick={handleResetDraft}
                    >
                      还原修改
                    </Button>
                    <Button
                      type="submit"
                      variant="primary"
                      size="sm"
                      loading={isSaving}
                      disabled={!effectiveIsDirty || isOverwriting}
                    >
                      {isSaving ? "正在保存…" : "保存配置"}
                    </Button>
                  </div>
                </div>
              </form>

              {/* 号池密钥管理子区（随会话种子同步擦除未提交的新增/编辑私钥草稿） */}
              <ChannelKeyPoolSection
                key={`pool-${displayChannel.id}-${numericResetSeed}`}
                channel={displayChannel}
              />

              {/* 底部渠道危险删除区 */}
              <div className="mt-auto flex flex-wrap items-center justify-between gap-2 border-t pt-4">
                <Button
                  type="button"
                  variant="destructive-soft"
                  size="sm"
                  onClick={() => setDeleteChannelOpen(true)}
                >
                  <Trash2Icon className="size-3.5" />
                  <span>删除上游渠道</span>
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => onOpenChange(false)}
                >
                  完成并收起
                </Button>
              </div>
            </>
          )}
        </SheetContent>
      </Sheet>

      {/* 删除整个渠道的危险确认框 */}
      <AlertDialog
        open={deleteChannelOpen}
        onOpenChange={(next) => {
          if (!isDeletingChannel) setDeleteChannelOpen(next);
        }}
      >
        <AlertDialogContent lockClose={isDeletingChannel}>
          <AlertDialogHeader>
            <AlertDialogMedia>
              <ShieldAlertIcon />
            </AlertDialogMedia>
            <AlertDialogTitle>确认删除上游渠道？</AlertDialogTitle>
            <AlertDialogDescription>
              将永久删除渠道「{displayChannel?.name ?? "—"}」及其下属全部{" "}
              {displayChannel?.keys.length ?? 0} 把加密号池密钥。删除后新请求将立即切往其余可用渠道，此操作无法撤销。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={isDeletingChannel}>取消</AlertDialogCancel>
            <AlertDialogAction
              loading={isDeletingChannel}
              onClick={(e) => {
                e.preventDefault();
                void handleConfirmDeleteChannel();
              }}
            >
              {isDeletingChannel ? "正在删除…" : "确认删除渠道"}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
