import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import {
  AlertTriangleIcon,
  CheckIcon,
  ChevronRightIcon,
  ClipboardPasteIcon,
  CopyIcon,
  KeyRoundIcon,
  LoaderCircleIcon,
  RefreshCwIcon,
  RotateCcwIcon,
  SendHorizontalIcon,
  ShieldAlertIcon,
  SquareIcon,
  TerminalIcon,
} from "lucide-react";
import { type KeyboardEvent, useEffect, useRef, useState } from "react";
import { ErrorBoundary } from "react-error-boundary";
import { toast } from "sonner";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { type NumericDraftHandle, NumericDraftInput, PasswordInput } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Panel } from "@/components/ui/panel";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import {
  copyText,
  formatInteger,
  formatShortcutKey,
  getCalibratedNowMs,
} from "@/shared/format";
import { useCoarseNowMs, usePollInterval } from "@/shared/polling";
import { bootstrapQueryOptions } from "@/shared/queryKeys";

import { CodePreviewPanel } from "./CodePreviewPanel";
import { ModelCombobox } from "./ModelCombobox";
import {
  buildMetadataCapsules,
  buildPlaygroundRequest,
  countUnicodeChars,
  type CredentialMode,
  getPhaseBadgeMeta,
  maskApiKeyForPreview,
  resolveUsableVirtualKeys,
  validatePlaygroundDraft,
} from "./playgroundModel";
import { usePlaygroundKeysQuery, usePlaygroundSession } from "./sseStreamClient";

function PlaygroundWorkbenchInner() {
  const { pollSec } = usePollInterval();
  const coarseNowMs = useCoarseNowMs();
  const calibratedNowMs = getCalibratedNowMs(coarseNowMs);

  const { data: boot } = useQuery(bootstrapQueryOptions(pollSec));
  const keysQuery = usePlaygroundKeysQuery(pollSec);

  const {
    draft,
    codeLang,
    runState,
    updateDraft,
    setCodeLang,
    startStream,
    stopStream,
    resetOutput,
  } = usePlaygroundSession(boot?.session.userId);

  const maxTokensRef = useRef<NumericDraftHandle>(null);
  const temperatureRef = useRef<NumericDraftHandle>(null);

  const [copiedOutput, setCopiedOutput] = useState(false);
  const copyOutputTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyOutputTimerRef.current !== null) {
        window.clearTimeout(copyOutputTimerRef.current);
      }
    };
  }, []);

  const availableModels = boot?.availableModels ?? [];
  const allKeys = keysQuery.data?.keys ?? [];
  const usableKeys = resolveUsableVirtualKeys(allKeys, calibratedNowMs);

  // 派生有效模型与默认可用子 Key（零额外 useEffect 级联改写，同时保留用户跨页选择）
  const effectiveModel = draft.model.trim() || availableModels[0]?.modelId || "gpt-4o-mini";
  const effectiveVirtualKeyId =
    usableKeys.some((k) => k.id === draft.virtualKeyId)
      ? draft.virtualKeyId
      : (usableKeys[0]?.id ?? "");

  const effectiveDraft = {
    ...draft,
    model: effectiveModel,
    virtualKeyId: effectiveVirtualKeyId,
  };

  const selectedKeyEntity =
    effectiveDraft.credentialMode === "keyId"
      ? (usableKeys.find((k) => k.id === effectiveDraft.virtualKeyId) ?? null)
      : null;

  const activePreviewKeyMask =
    effectiveDraft.credentialMode === "keyId"
      ? (selectedKeyEntity?.keyMask ?? null)
      : maskApiKeyForPreview(effectiveDraft.rawApiKey);

  const isRunning = runState.phase === "connecting" || runState.phase === "streaming";
  const badgeMeta = getPhaseBadgeMeta(runState);
  const validation = validatePlaygroundDraft(effectiveDraft, usableKeys);
  const capsules = buildMetadataCapsules(runState);
  const sendShortcutLabel = formatShortcutKey("Enter");

  const whitelistMismatch =
    selectedKeyEntity !== null &&
    selectedKeyEntity.allowedModels.length > 0 &&
    !selectedKeyEntity.allowedModels.includes(effectiveModel);

  const handleSend = async () => {
    if (isRunning) return;

    // L2 微交互硬契约：快捷键或按钮发送前，强制先提交两个未失焦数值输入框的草稿值
    const committedMaxTokens = maxTokensRef.current?.commitDraft() ?? effectiveDraft.maxTokens;
    const committedTemperature =
      temperatureRef.current?.commitDraft() ?? effectiveDraft.temperature;

    const syncedDraft = {
      ...effectiveDraft,
      maxTokens: committedMaxTokens,
      temperature: committedTemperature,
    };

    const check = validatePlaygroundDraft(syncedDraft, usableKeys);
    if (!check.valid) {
      if (check.reason) {
        toast.error(check.reason);
      }
      return;
    }

    const requestPayload = buildPlaygroundRequest(syncedDraft, availableModels[0]?.modelId, {
      maxTokens: committedMaxTokens,
      temperature: committedTemperature,
    });

    await startStream(requestPayload, activePreviewKeyMask);
  };

  const handlePromptKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.nativeEvent.isComposing) return;
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key === "Enter") {
      e.preventDefault();
      if (!isRunning) {
        void handleSend();
      }
    }
  };

  const handleCopyOutput = async () => {
    if (!runState.content) return;
    const ok = await copyText(runState.content);
    if (ok) {
      setCopiedOutput(true);
      if (copyOutputTimerRef.current !== null) {
        window.clearTimeout(copyOutputTimerRef.current);
      }
      copyOutputTimerRef.current = window.setTimeout(() => {
        setCopiedOutput(false);
        copyOutputTimerRef.current = null;
      }, 1600);
      toast.success("已复制模型输出正文");
    } else {
      toast.error("复制失败，请手动选中文本复制");
    }
  };

  const isRateLimitError =
    runState.error?.status === 429 || runState.error?.code === "RATE_LIMITED";

  return (
    <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,1.35fr)_minmax(0,0.95fr)]">
      {/* ==================== 左侧主工作台（L2 五段式 7 态范式） ==================== */}
      <Panel
        eyebrow="SLICE 6 · STREAM PLAYGROUND"
        title="7 态在线流式调试台"
        description="复用同一套虚拟子密钥鉴权、故障切换与纳美元向上取整原子结算链路在线联调。"
        errorHighlight={runState.phase === "error" || runState.phase === "interrupted"}
        action={
          /* ---------- 第一段：头部 7 态语义状态徽标 ---------- */
          <div aria-live="polite" className="flex flex-wrap items-center justify-end gap-2">
            <Badge
              variant={badgeMeta.variant}
              dot={badgeMeta.dot}
              pixel={badgeMeta.pixel}
              data-testid="playground-phase-badge"
              data-phase={runState.phase}
            >
              {badgeMeta.label}
            </Badge>
            {runState.phase !== "idle" && !isRunning && (
              <Button
                variant="ghost"
                size="xs"
                onClick={resetOutput}
                aria-label="重置调试台输出状态"
              >
                <RotateCcwIcon className="size-3" />
                <span>重置</span>
              </Button>
            )}
          </div>
        }
        bodyClassName="gap-4"
      >
        {/* ---------- 第二段：紧凑参数网格（Combobox 整行 + 次级参数并排 + 提示词） ---------- */}
        <div className="flex flex-col gap-4">
          {/* 2.1 主对象：搜索型模型 Combobox 占整行 */}
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center justify-between gap-2">
              <Label htmlFor="pg-model-combobox">目标调测模型</Label>
              <span className="text-xs text-muted-foreground">
                显示百万 Token 输入 / 输出标准定价
              </span>
            </div>
            <ModelCombobox
              id="pg-model-combobox"
              value={effectiveModel}
              models={availableModels}
              disabled={isRunning}
              onChange={(nextModel) => updateDraft({ model: nextModel })}
            />
          </div>

          {/* 2.2 次级参数并排网格：凭据模式 + Max Tokens + Temperature */}
          <div className="grid items-start gap-3.5 md:grid-cols-12">
            {/* 凭据模式与子密钥选择 / 粘贴 / 空态引导 */}
            <div className="flex flex-col gap-1.5 md:col-span-6">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <Label htmlFor="pg-credential-control">鉴权凭据</Label>
                <ToggleGroup
                  type="single"
                  size="sm"
                  value={effectiveDraft.credentialMode}
                  onValueChange={(val) => {
                    if (val === "keyId" || val === "rawKey") {
                      updateDraft({ credentialMode: val as CredentialMode });
                    }
                  }}
                  aria-label="切换虚拟子密钥鉴权方式"
                >
                  <ToggleGroupItem value="keyId" disabled={isRunning}>
                    已有子 Key
                  </ToggleGroupItem>
                  <ToggleGroupItem value="rawKey" disabled={isRunning}>
                    粘贴明文
                  </ToggleGroupItem>
                </ToggleGroup>
              </div>

              {effectiveDraft.credentialMode === "keyId" ? (
                keysQuery.data !== undefined && usableKeys.length === 0 ? (
                  /* 无可用子 Key 时的温和引导空态：一键跳转 /keys 或切换为粘贴明文模式 */
                  <div
                    data-testid="playground-no-keys-guide"
                    className="flex flex-col gap-2.5 rounded-lg bg-sunken p-3 text-xs"
                  >
                    <div className="flex items-start gap-2">
                      <KeyRoundIcon
                        className="mt-0.5 size-4 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                      <div className="min-w-0">
                        <p className="font-medium text-foreground">
                          {allKeys.length === 0
                            ? "当前账号尚未签发任何虚拟子 Key"
                            : "当前已有的虚拟子 Key 均已停用或过期"}
                        </p>
                        <p className="mt-0.5 text-muted-foreground">
                          您可以前往密钥工作台创建子 Key，或直接粘贴刚签发的{" "}
                          <code className="font-mono text-ink-2">sk-pilot-...</code> 明文联调。
                        </p>
                      </div>
                    </div>
                    <div className="flex flex-wrap items-center gap-2">
                      <Button asChild variant="outline" size="xs">
                        <Link to="/keys">
                          <KeyRoundIcon className="size-3" />
                          <span>前往创建子 Key</span>
                        </Link>
                      </Button>
                      <Button
                        variant="secondary"
                        size="xs"
                        onClick={() => updateDraft({ credentialMode: "rawKey" })}
                      >
                        <ClipboardPasteIcon className="size-3" />
                        <span>切换粘贴明文模式</span>
                      </Button>
                    </div>
                  </div>
                ) : (
                  <div className="flex flex-col gap-1">
                    <Select
                      value={effectiveVirtualKeyId}
                      onValueChange={(nextId) => updateDraft({ virtualKeyId: nextId })}
                      disabled={isRunning || usableKeys.length === 0}
                    >
                      <SelectTrigger id="pg-credential-control" aria-label="选择已启用的虚拟子密钥">
                        <SelectValue
                          placeholder={
                            keysQuery.isPending ? "正在加载虚拟子 Key…" : "选择虚拟子 Key"
                          }
                        />
                      </SelectTrigger>
                      <SelectContent>
                        {usableKeys.map((k) => (
                          <SelectItem key={k.id} value={k.id}>
                            <span>{k.name}</span>
                            <span className="ml-2 font-mono text-xs text-muted-foreground">
                              {k.keyMask}
                            </span>
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>

                    {whitelistMismatch && selectedKeyEntity && (
                      <p className="text-xs text-warn">
                        所选子 Key 模型白名单仅限{" "}
                        <code className="font-mono">
                          {selectedKeyEntity.allowedModels.join(", ")}
                        </code>
                        ，调用当前模型将触发 403 拦截。
                      </p>
                    )}
                  </div>
                )
              ) : (
                <div className="flex flex-col gap-1">
                  <PasswordInput
                    id="pg-credential-control"
                    autoComplete="off"
                    spellCheck={false}
                    disabled={isRunning}
                    value={effectiveDraft.rawApiKey}
                    onChange={(e) => updateDraft({ rawApiKey: e.target.value })}
                    placeholder="粘贴刚签发的 sk-pilot-..."
                  />
                  <span className="text-xs text-muted-foreground">
                    仅保存在当前会话内存中，切换账号或退出时自动擦除
                  </span>
                </div>
              )}
            </div>

            {/* Max Tokens（NumericDraftInput 半输入安全草稿） */}
            <div className="flex flex-col gap-1.5 md:col-span-3">
              <div className="flex h-7 items-center">
                <Label htmlFor="pg-max-tokens">Max Tokens</Label>
              </div>
              <NumericDraftInput
                id="pg-max-tokens"
                ref={maxTokensRef}
                value={effectiveDraft.maxTokens}
                min={1}
                max={128_000}
                integer={true}
                disabled={isRunning}
                onCommit={(nextVal) => updateDraft({ maxTokens: nextVal })}
              />
              <span className="text-xs text-muted-foreground">上限范围 1 – 128,000</span>
            </div>

            {/* Temperature（NumericDraftInput 小数安全草稿） */}
            <div className="flex flex-col gap-1.5 md:col-span-3">
              <div className="flex h-7 items-center">
                <Label htmlFor="pg-temperature">Temperature</Label>
              </div>
              <NumericDraftInput
                id="pg-temperature"
                ref={temperatureRef}
                value={effectiveDraft.temperature}
                min={0}
                max={2}
                integer={false}
                disabled={isRunning}
                onCommit={(nextVal) => updateDraft({ temperature: nextVal })}
              />
              <span className="text-xs text-muted-foreground">采样温度 0.0 – 2.0</span>
            </div>
          </div>

          {/* 2.3 System & User 提示词输入区（支持 Ctrl/Cmd + Enter 快捷发送） */}
          <div className="flex flex-col gap-3">
            <div className="flex flex-col gap-1.5">
              <div className="flex items-center justify-between gap-2">
                <Label htmlFor="pg-system-prompt">System 提示词（可选）</Label>
                <span className="text-xs text-muted-foreground">留空则不注入 system 消息</span>
              </div>
              <Textarea
                id="pg-system-prompt"
                rows={2}
                disabled={isRunning}
                value={effectiveDraft.systemPrompt}
                onChange={(e) => updateDraft({ systemPrompt: e.target.value })}
                onKeyDown={handlePromptKeyDown}
                placeholder="设定角色指令或输出格式约束（留空则省略）…"
                className="min-h-16"
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <Label htmlFor="pg-user-prompt">User 提示词</Label>
                <span className="inline-flex items-center gap-1 text-xs text-muted-foreground">
                  <span>按</span>
                  <kbd className="rounded-xs bg-sunken px-1.5 py-0.5 font-pixel text-pixel tracking-[1px] text-ink-2">
                    {sendShortcutLabel}
                  </kbd>
                  <span>快捷发送</span>
                </span>
              </div>
              <Textarea
                id="pg-user-prompt"
                rows={4}
                disabled={isRunning}
                value={effectiveDraft.userPrompt}
                onChange={(e) => updateDraft({ userPrompt: e.target.value })}
                onKeyDown={handlePromptKeyDown}
                placeholder="输入待验证的用户提示词…"
                className="min-h-24"
              />
            </div>
          </div>
        </div>

        {/* ---------- 第三段：单一动作位原地切换（流式开关在左，主按钮/停止键在右） ---------- */}
        <div className="flex flex-wrap items-center justify-between gap-3 border-y py-3">
          <div className="flex items-center gap-2.5">
            <Switch
              id="pg-stream-switch"
              checked={effectiveDraft.stream}
              disabled={isRunning}
              onCheckedChange={(checked) => updateDraft({ stream: checked })}
            />
            <div className="min-w-0">
              <Label htmlFor="pg-stream-switch" className="cursor-pointer text-foreground">
                流式输出 (stream)
              </Label>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-3">
            {!isRunning && validation.reason && (
              <span className="text-xs text-muted-foreground">{validation.reason}</span>
            )}

            {isRunning ? (
              /* connecting | streaming 期间原地切换为柔红危险态停止按钮，配实心方块图标 */
              <Button
                variant="destructive-soft"
                onClick={stopStream}
                data-testid="playground-stop-button"
              >
                <SquareIcon className="size-3.5 fill-current" aria-hidden="true" />
                <span>停止生成</span>
              </Button>
            ) : validation.valid ? (
              /* 全视图唯一落日渐变主按钮 (variant="cta") */
              <Button
                variant="cta"
                onClick={() => void handleSend()}
                aria-keyshortcuts="Control+Enter Meta+Enter"
                data-testid="playground-send-button"
              >
                <SendHorizontalIcon className="size-4" aria-hidden="true" />
                <span>发送请求</span>
              </Button>
            ) : (
              /* L2 Radix 禁用原因键盘 Tab 可达包装 */
              <Tooltip>
                <TooltipTrigger asChild>
                  <span
                    tabIndex={0}
                    className="inline-flex rounded-md outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  >
                    <Button
                      variant="cta"
                      disabled
                      aria-label={`发送请求：${validation.reason ?? "参数未就绪"}`}
                      data-testid="playground-send-button"
                    >
                      <SendHorizontalIcon className="size-4" aria-hidden="true" />
                      <span>发送请求</span>
                    </Button>
                  </span>
                </TooltipTrigger>
                <TooltipContent>{validation.reason}</TooltipContent>
              </Tooltip>
            )}
          </div>
        </div>

        {/* ---------- 第四段：元信息胶囊带（仅展示已到达有效指标，无值不占位、绝不显 NaN） ---------- */}
        {capsules.length > 0 && (
          <div
            data-testid="playground-meta-capsules"
            aria-label="本次请求结算与延迟指标"
            className="flex flex-wrap items-center gap-1.5"
          >
            {capsules.map((cap) => (
              <div
                key={cap.id}
                className="inline-flex items-center gap-1.5 rounded-sm bg-sunken px-2.5 py-1 text-xs"
              >
                <span className="text-muted-foreground">{cap.label}</span>
                <span
                  className={cn(
                    "font-mono font-medium tabular-nums",
                    cap.tone === "ok"
                      ? "text-ok"
                      : cap.tone === "warn"
                        ? "text-warn"
                        : "text-foreground",
                  )}
                >
                  {cap.value}
                </span>
              </div>
            ))}
          </div>
        )}

        {/* ---------- 第五段：原生 <details> 思考折叠块 + min-h-64 保底主输出区 ---------- */}
        <div className="flex flex-col gap-3">
          {runState.reasoning.length > 0 && (
            <details
              open={runState.phase === "streaming" && runState.content.length === 0 ? true : undefined}
              className="group rounded-lg bg-sunken px-3.5 py-2.5"
            >
              <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-ink-2 select-none [&::-webkit-details-marker]:hidden">
                <span className="inline-flex items-center gap-1.5">
                  <ChevronRightIcon
                    className="size-3.5 shrink-0 text-muted-foreground transition-transform duration-150 group-open:rotate-90"
                    aria-hidden="true"
                  />
                  <span>思考过程 (Reasoning)</span>
                </span>
                <Badge variant="outline" className="font-mono tabular-nums">
                  {formatInteger(countUnicodeChars(runState.reasoning))} 字
                </Badge>
              </summary>
              <pre className="mt-2.5 max-h-56 overflow-auto border-t pt-2.5 whitespace-pre-wrap break-words font-mono text-xs leading-relaxed text-ink-2">
                <code>{runState.reasoning}</code>
              </pre>
            </details>
          )}

          {/* 主输出区（min-h-64 防塌陷，异常或中断完整保留已收到的正文 + 底部等宽 role="alert"） */}
          <div
            data-testid="playground-output-box"
            className="flex min-h-64 flex-col justify-between gap-3 rounded-lg bg-sunken p-4"
          >
            <div className="flex flex-col gap-2.5">
              <div className="flex items-center justify-between gap-2">
                <span className="eyebrow">RESPONSE STREAM</span>
                {runState.content.length > 0 && (
                  <Button
                    variant="ghost"
                    size="xs"
                    onClick={() => void handleCopyOutput()}
                    aria-label="复制模型输出正文"
                  >
                    {copiedOutput ? (
                      <CheckIcon className="size-3.5 text-ok" />
                    ) : (
                      <CopyIcon className="size-3.5" />
                    )}
                    <span>{copiedOutput ? "已复制" : "复制正文"}</span>
                  </Button>
                )}
              </div>

              {runState.content.length > 0 ? (
                <div className="whitespace-pre-wrap break-words text-base leading-relaxed text-foreground">
                  {runState.content}
                </div>
              ) : runState.phase === "idle" ? (
                <div className="flex flex-col items-center justify-center gap-2 py-12 text-center">
                  <TerminalIcon className="size-6 text-muted-foreground" aria-hidden="true" />
                  <p className="text-sm font-medium text-foreground">{badgeMeta.summary}</p>
                  <p className="max-w-md text-xs text-muted-foreground">
                    实时统计首包延迟（TTFT）、每秒吞吐（TPS）、精确或兜底估算 Token 与纳美元实扣明细，调用正文绝不落库。
                  </p>
                </div>
              ) : runState.phase === "connecting" ? (
                <div className="flex items-center gap-2.5 py-10 text-sm text-ink-2">
                  <LoaderCircleIcon
                    className="size-4 shrink-0 animate-spin text-muted-foreground"
                    aria-hidden="true"
                  />
                  <span>正在建立流式通道并等待上游首个增量数据包…</span>
                </div>
              ) : runState.phase === "streaming" ? (
                <div className="flex items-center gap-2.5 py-10 text-sm text-ink-2">
                  <LoaderCircleIcon
                    className="size-4 shrink-0 animate-spin text-ok"
                    aria-hidden="true"
                  />
                  <span>流式连接已就绪，正在接收增量内容…</span>
                </div>
              ) : runState.phase === "stopped" ? (
                <p className="py-8 text-sm text-muted-foreground">
                  已在收到首包正文前手动停止本次生成。
                </p>
              ) : runState.phase === "ok" ? (
                <p className="py-8 text-sm text-muted-foreground">
                  请求已完成（上游返回空正文）。
                </p>
              ) : (
                <p className="py-4 text-sm text-muted-foreground">
                  本次请求未产出响应正文，请核对下方诊断详情。
                </p>
              )}
            </div>

            {(runState.phase === "error" || runState.phase === "interrupted") &&
              runState.error !== null && (
                <div
                  role="alert"
                  data-testid="playground-error-alert"
                  className={cn(
                    "flex items-start gap-2.5 rounded-md px-3.5 py-3 font-mono text-xs leading-5",
                    isRateLimitError ? "bg-warn-soft text-warn" : "bg-err-soft text-err",
                  )}
                >
                  {isRateLimitError ? (
                    <AlertTriangleIcon className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
                  ) : (
                    <ShieldAlertIcon className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
                  )}
                  <div className="flex min-w-0 flex-1 flex-col gap-1 break-words">
                    <p className="font-medium">
                      [{runState.error.status ? `${runState.error.status} ` : ""}
                      {runState.error.code}] {runState.error.message}
                    </p>
                    {isRateLimitError &&
                      typeof runState.error.retryAfterSec === "number" &&
                      runState.error.retryAfterSec > 0 && (
                        <p className="text-ink-2">
                          退避提示：触发速率限制（Retry-After: {runState.error.retryAfterSec}s），建议等待至少{" "}
                          {runState.error.retryAfterSec} 秒后再重新发起请求。
                        </p>
                      )}
                    {runState.error.requestId && (
                      <p className="text-ink-2">Request ID: {runState.error.requestId}</p>
                    )}
                  </div>
                </div>
              )}
          </div>
        </div>
      </Panel>

      {/* ==================== 右侧 / 底部：结构化接入代码预览 ==================== */}
      <CodePreviewPanel
        draft={effectiveDraft}
        keyMask={activePreviewKeyMask}
        codeLang={codeLang}
        onCodeLangChange={setCodeLang}
      />
    </div>
  );
}

export function PlaygroundPage() {
  return (
    <ErrorBoundary
      fallbackRender={({ error, resetErrorBoundary }) => (
        <Panel eyebrow="WORKBENCH GUARD" title="在线流式调试台局部异常" errorHighlight>
          <p className="text-sm text-err">
            {error instanceof Error ? error.message : "调试台渲染发生未知异常"}
          </p>
          <div className="mt-3">
            <Button variant="outline" size="sm" onClick={resetErrorBoundary}>
              <RefreshCwIcon className="size-3.5" />
              <span>重试加载调试台</span>
            </Button>
          </div>
        </Panel>
      )}
    >
      <PlaygroundWorkbenchInner />
    </ErrorBoundary>
  );
}
