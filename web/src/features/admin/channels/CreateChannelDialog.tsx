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
import {
  Input,
  type NumericDraftHandle,
  NumericDraftInput,
  PasswordInput,
} from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { ApiClientError } from "@/shared/api";
import { queryKeys } from "@/shared/queryKeys";
import type { ChannelDto, ChannelProtocol, ListChannelsResponse } from "@/shared/types";

import { parseModelMapText, shouldWarnMissingOpenAiV1Path } from "./model";
import { createAdminChannel, formatApiErrorMessage } from "./queries";

export interface CreateChannelDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCreated?: (channel: ChannelDto) => void;
}

interface CreateDraftState {
  name: string;
  baseUrl: string;
  upstreamProtocol: ChannelProtocol;
  useOutboundProxy: boolean;
  priority: number;
  weight: number;
  timeoutMs: number;
  injectIncludeUsage: boolean;
  modelMapText: string;
  initialKeyLabel: string;
  initialKeySecret: string;
}

const INITIAL_CREATE_DRAFT: CreateDraftState = {
  name: "",
  baseUrl: "",
  upstreamProtocol: "openai",
  useOutboundProxy: true,
  priority: 1,
  weight: 100,
  timeoutMs: 30_000,
  injectIncludeUsage: true,
  modelMapText: "",
  initialKeyLabel: "",
  initialKeySecret: "",
};

export function CreateChannelDialog({
  open,
  onOpenChange,
  onCreated,
}: CreateChannelDialogProps) {
  const queryClient = useQueryClient();
  const [prevOpen, setPrevOpen] = useState(open);
  const [draft, setDraft] = useState<CreateDraftState>(INITIAL_CREATE_DRAFT);
  const [nameError, setNameError] = useState<string | null>(null);
  const [baseUrlError, setBaseUrlError] = useState<string | null>(null);
  const [isSsrfBlocked, setIsSsrfBlocked] = useState(false);
  const [modelMapError, setModelMapError] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [sessionResetKey, setSessionResetKey] = useState(0);

  const priorityRef = useRef<NumericDraftHandle>(null);
  const weightRef = useRef<NumericDraftHandle>(null);
  const timeoutRef = useRef<NumericDraftHandle>(null);

  // L1 一次性新建弹窗退场保活：仅在 open 由 false -> true 时重置草稿，关闭退场 200ms 内保留内容防闪空
  if (open !== prevOpen) {
    setPrevOpen(open);
    if (open) {
      setDraft(INITIAL_CREATE_DRAFT);
      setNameError(null);
      setBaseUrlError(null);
      setIsSsrfBlocked(false);
      setModelMapError(null);
      setFormError(null);
      setSessionResetKey((k) => k + 1);
    }
  }

  const handleSubmit = async (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (isSubmitting) return;

    const committedPriority = priorityRef.current?.commitDraft() ?? draft.priority;
    const committedWeight = weightRef.current?.commitDraft() ?? draft.weight;
    const committedTimeout = timeoutRef.current?.commitDraft() ?? draft.timeoutMs;

    setNameError(null);
    setBaseUrlError(null);
    setIsSsrfBlocked(false);
    setModelMapError(null);
    setFormError(null);

    const trimmedName = draft.name.trim();
    const trimmedBaseUrl = draft.baseUrl.trim();
    let hasValidationIssue = false;

    if (!trimmedName) {
      setNameError("请输入上游渠道名称");
      hasValidationIssue = true;
    }
    if (!trimmedBaseUrl) {
      setBaseUrlError("请输入上游 Base URL（如 https://api.openai.com/v1）");
      hasValidationIssue = true;
    }

    const parsedMap = parseModelMapText(draft.modelMapText);
    if (!parsedMap.ok) {
      setModelMapError(parsedMap.error);
      hasValidationIssue = true;
    }

    if (hasValidationIssue || !parsedMap.ok) {
      return;
    }

    const trimmedSecret = draft.initialKeySecret.trim();
    const initialKeys =
      trimmedSecret.length > 0
        ? [
            {
              label: draft.initialKeyLabel.trim() || "主力凭证 #1",
              secret: trimmedSecret,
            },
          ]
        : undefined;

    setIsSubmitting(true);
    try {
      const res = await createAdminChannel({
        name: trimmedName,
        baseUrl: trimmedBaseUrl,
        upstreamProtocol: draft.upstreamProtocol,
        useOutboundProxy: draft.useOutboundProxy,
        priority: committedPriority,
        weight: committedWeight,
        timeoutMs: committedTimeout,
        enabled: true,
        injectIncludeUsage: draft.injectIncludeUsage,
        modelMap: parsedMap.value,
        ...(initialKeys ? { initialKeys } : {}),
      });

      queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, (old) =>
        old
          ? {
              serverNowMs: res.serverNowMs,
              channels: [...old.channels, res.channel],
            }
          : {
              serverNowMs: res.serverNowMs,
              channels: [res.channel],
            },
      );
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminChannels });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });

      toast.success(`已创建上游渠道「${res.channel.name}」`);
      onOpenChange(false);
      onCreated?.(res.channel);
    } catch (err) {
      if (err instanceof ApiClientError) {
        if (err.code === "SSRF_BLOCKED" || err.fields?.["baseUrl"]) {
          const reason = err.fields?.["baseUrl"] ?? err.message;
          setIsSsrfBlocked(err.code === "SSRF_BLOCKED");
          setBaseUrlError(
            err.code === "SSRF_BLOCKED" ? `SSRF_BLOCKED：${reason}` : reason,
          );
          return;
        }
      }
      setFormError(formatApiErrorMessage(err, "创建上游渠道失败，请检查输入后重试"));
    } finally {
      setIsSubmitting(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!isSubmitting) onOpenChange(next);
      }}
    >
      <DialogContent lockClose={isSubmitting} className="sm:max-w-xl">
        <DialogHeader>
          <span className="eyebrow">NEW UPSTREAM CHANNEL</span>
          <DialogTitle>新建上游渠道</DialogTitle>
          <DialogDescription>
            配置 OpenAI 兼容或 Anthropic 原生上游服务端点、故障转移优先级与可选初始密钥。
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={(e) => void handleSubmit(e)} className="grid gap-4">
          {formError && (
            <div
              role="alert"
              className="flex items-start gap-2 rounded-lg bg-err-soft p-3 text-xs text-err"
            >
              <ShieldAlertIcon className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
              <span>{formError}</span>
            </div>
          )}

          <div className="grid gap-3.5 sm:grid-cols-2">
            <div className="flex flex-col gap-1.5 sm:col-span-2">
              <Label htmlFor="create-ch-name">渠道名称</Label>
              <Input
                id="create-ch-name"
                value={draft.name}
                onChange={(e) => {
                  setDraft((prev) => ({ ...prev, name: e.target.value }));
                  if (nameError) setNameError(null);
                }}
                placeholder="例如：OpenAI US-West 灾备池"
                aria-invalid={Boolean(nameError)}
                aria-describedby={nameError ? "create-ch-name-err" : undefined}
                disabled={isSubmitting}
              />
              {nameError && (
                <p id="create-ch-name-err" role="alert" className="text-xs text-err">
                  {nameError}
                </p>
              )}
            </div>

            <div className="flex flex-col gap-1.5 sm:col-span-2">
              <Label>接口协议</Label>
              <ToggleGroup
                type="single"
                size="sm"
                aria-label="接口协议"
                value={draft.upstreamProtocol}
                onValueChange={(val) => {
                  if (val === "openai" || val === "anthropic") {
                    setDraft((prev) => ({ ...prev, upstreamProtocol: val }));
                  }
                }}
                className="w-full"
              >
                <ToggleGroupItem value="openai" disabled={isSubmitting} className="flex-1">
                  OpenAI 兼容
                </ToggleGroupItem>
                <ToggleGroupItem value="anthropic" disabled={isSubmitting} className="flex-1">
                  Anthropic 原生
                </ToggleGroupItem>
              </ToggleGroup>
            </div>

            <div className="flex flex-col gap-1.5 sm:col-span-2">
              <Label htmlFor="create-ch-baseurl">上游 Base URL</Label>
              <Input
                id="create-ch-baseurl"
                value={draft.baseUrl}
                onChange={(e) => {
                  setDraft((prev) => ({ ...prev, baseUrl: e.target.value }));
                  if (baseUrlError) {
                    setBaseUrlError(null);
                    setIsSsrfBlocked(false);
                  }
                }}
                placeholder={
                  draft.upstreamProtocol === "anthropic"
                    ? "https://api.anthropic.com"
                    : "https://api.openai.com/v1"
                }
                spellCheck={false}
                autoComplete="off"
                className="font-mono"
                aria-invalid={Boolean(baseUrlError)}
                aria-describedby={
                  baseUrlError ? "create-ch-baseurl-err" : "create-ch-baseurl-hint"
                }
                disabled={isSubmitting}
              />
              {baseUrlError ? (
                <div
                  id="create-ch-baseurl-err"
                  role="alert"
                  className="flex items-start gap-2 rounded-md bg-err-soft px-3 py-2 text-xs text-err"
                >
                  <ShieldAlertIcon className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
                  <span>
                    {isSsrfBlocked
                      ? `${baseUrlError}（当前填写草稿已保留，请更换为合法的公网 HTTPS 上游端点）`
                      : baseUrlError}
                  </span>
                </div>
              ) : shouldWarnMissingOpenAiV1Path(draft.upstreamProtocol, draft.baseUrl) ? (
                <span id="create-ch-baseurl-hint" className="text-xs font-medium text-warn">
                  常见 OpenAI 兼容端点需带 /v1（如 https://api.openai.com/v1）
                </span>
              ) : (
                <span id="create-ch-baseurl-hint" className="text-xs text-muted-foreground">
                  {draft.upstreamProtocol === "anthropic"
                    ? "官方填 https://api.anthropic.com（或已带 /v1 的中转地址），网关将智能防重复拼接。"
                    : "默认拦截回环、内网私有网段与云元数据地址 169.254.169.254（SSRF 防护）。"}
                </span>
              )}
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="create-ch-priority">优先级 (1=P1 主力)</Label>
              <NumericDraftInput
                key={`prio-${sessionResetKey}`}
                ref={priorityRef}
                id="create-ch-priority"
                value={draft.priority}
                min={1}
                max={1_000}
                onCommit={(v) => setDraft((prev) => ({ ...prev, priority: v }))}
                disabled={isSubmitting}
              />
              <span className="text-xs text-muted-foreground">数值越小越优先调度</span>
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="create-ch-weight">同级权重 (1–1000)</Label>
              <NumericDraftInput
                key={`weight-${sessionResetKey}`}
                ref={weightRef}
                id="create-ch-weight"
                value={draft.weight}
                min={1}
                max={1_000}
                onCommit={(v) => setDraft((prev) => ({ ...prev, weight: v }))}
                disabled={isSubmitting}
              />
              <span className="text-xs text-muted-foreground">同优先级按权重比例分发</span>
            </div>

            <div className="flex flex-col gap-1.5 sm:col-span-2">
              <Label htmlFor="create-ch-timeout">上游超时上限 (ms, 1000–300000)</Label>
              <NumericDraftInput
                key={`timeout-${sessionResetKey}`}
                ref={timeoutRef}
                id="create-ch-timeout"
                value={draft.timeoutMs}
                min={1_000}
                max={300_000}
                onCommit={(v) => setDraft((prev) => ({ ...prev, timeoutMs: v }))}
                disabled={isSubmitting}
              />
            </div>

            <div className="flex items-center justify-between gap-3 rounded-lg bg-sunken px-3.5 py-2.5 sm:col-span-2">
              <div className="min-w-0">
                <Label htmlFor="create-ch-outbound-proxy" className="text-foreground">
                  遵循系统出站代理
                </Label>
                <p className="text-xs text-muted-foreground">
                  进程配置 PILOT_OUTBOUND_PROXY 时走系统代理池；国内直连渠道可关闭此开关分流直连。
                </p>
              </div>
              <Switch
                id="create-ch-outbound-proxy"
                checked={draft.useOutboundProxy}
                onCheckedChange={(checked) =>
                  setDraft((prev) => ({ ...prev, useOutboundProxy: checked }))
                }
                disabled={isSubmitting}
              />
            </div>

            <div className="flex items-center justify-between gap-3 rounded-lg bg-sunken px-3.5 py-2.5 sm:col-span-2">
              <div className="min-w-0">
                <Label htmlFor="create-ch-include-usage" className="text-foreground">
                  流式自动注入 include_usage
                </Label>
                <p className="text-xs text-muted-foreground">
                  仅作用于 OpenAI Chat Completions 流式请求（Responses 与 Anthropic 原生自动忽略）。
                </p>
              </div>
              <Switch
                id="create-ch-include-usage"
                checked={draft.injectIncludeUsage}
                onCheckedChange={(checked) =>
                  setDraft((prev) => ({ ...prev, injectIncludeUsage: checked }))
                }
                disabled={isSubmitting}
              />
            </div>

            <div className="flex flex-col gap-1.5 sm:col-span-2">
              <Label htmlFor="create-ch-modelmap">模型名称映射（可选）</Label>
              <Textarea
                id="create-ch-modelmap"
                value={draft.modelMapText}
                onChange={(e) => {
                  setDraft((prev) => ({ ...prev, modelMapText: e.target.value }));
                  if (modelMapError) setModelMapError(null);
                }}
                placeholder={"gpt-4o = gpt-4o-2024-11-20\ngpt-4o-mini = gpt-4o-mini-2024-07-18"}
                spellCheck={false}
                className="min-h-20 font-mono text-sm"
                aria-invalid={Boolean(modelMapError)}
                aria-describedby={
                  modelMapError ? "create-ch-modelmap-err" : "create-ch-modelmap-hint"
                }
                disabled={isSubmitting}
              />
              {modelMapError ? (
                <p id="create-ch-modelmap-err" role="alert" className="text-xs text-err">
                  {modelMapError}
                </p>
              ) : (
                <span id="create-ch-modelmap-hint" className="text-xs text-muted-foreground">
                  每行一条「逻辑模型 = 上游模型」，留空则直接透传请求的逻辑模型名。
                </span>
              )}
            </div>
          </div>

          {/* 初始上游密钥（可选） */}
          <div className="grid gap-3 rounded-lg bg-sunken p-3.5 sm:grid-cols-2">
            <div className="sm:col-span-2">
              <p className="text-xs font-medium text-foreground">初始号池加密密钥（可选）</p>
              <p className="text-xs text-muted-foreground">
                入库即经 AES-256-GCM 加密，创建后也可随时在渠道抽屉中增删多把密钥。
              </p>
            </div>
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="create-ch-key-label">密钥备注标签</Label>
              <Input
                id="create-ch-key-label"
                value={draft.initialKeyLabel}
                onChange={(e) =>
                  setDraft((prev) => ({ ...prev, initialKeyLabel: e.target.value }))
                }
                placeholder="例如：Tier-5 主号 #1"
                disabled={isSubmitting}
              />
            </div>
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="create-ch-key-secret">上游真实密钥</Label>
              <PasswordInput
                id="create-ch-key-secret"
                value={draft.initialKeySecret}
                onChange={(e) =>
                  setDraft((prev) => ({ ...prev, initialKeySecret: e.target.value }))
                }
                placeholder="sk-..."
                autoComplete="off"
                spellCheck={false}
                disabled={isSubmitting}
              />
            </div>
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
              {isSubmitting ? "正在创建…" : "创建上游渠道"}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
