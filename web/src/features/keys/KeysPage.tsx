import { useQuery } from "@tanstack/react-query";
import {
  CheckIcon,
  CopyIcon,
  KeyRoundIcon,
  PlusIcon,
  RefreshCwIcon,
  RotateCcwIcon,
  SearchXIcon,
  SlidersHorizontalIcon,
  Trash2Icon,
  TriangleAlertIcon,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { ErrorBoundary } from "react-error-boundary";
import { toast } from "sonner";

import { SunsetPixelMeter } from "@/components/motifs/SunsetPixelMeter";
import { Badge } from "@/components/ui/badge";
import { Button, IconAction } from "@/components/ui/button";
import { SearchInput } from "@/components/ui/input";
import { Panel } from "@/components/ui/panel";
import { Skeleton, useDelayedFlag } from "@/components/ui/skeleton";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { ApiClientError, getAnthropicBaseUrl, getDataPlaneBaseUrl } from "@/shared/api";
import {
  copyText,
  formatInteger,
  formatNanoUsd,
  formatRelativeAge,
  getCalibratedNowMs,
} from "@/shared/format";
import { useCoarseNowMs, usePollInterval } from "@/shared/polling";
import { bootstrapQueryOptions } from "@/shared/queryKeys";
import type { VirtualKeyDto } from "@/shared/types";

import { CreateKeyDialog } from "./CreateKeyDialog";
import { EditKeySheet } from "./EditKeySheet";
import {
  useKeysFilterStore,
  useKeysQuery,
  usePendingToggleKeyIds,
  useToggleKeyMutation,
} from "./keysApi";
import {
  computeKeyQuotaUsage,
  countKeysByStatus,
  filterVirtualKeys,
  type KeyStatusFilter,
  resolveKeyExpirationState,
  resolveKeyPrimaryStatus,
} from "./keysModel";
import { RevokeKeyDialog } from "./RevokeKeyDialog";

function KeysTableSkeleton() {
  return (
    <div
      data-skeleton=""
      role="status"
      aria-label="正在加载虚拟子密钥列表"
      className="surface flex flex-col gap-3 p-5"
    >
      <Skeleton className="h-8 w-full" />
      {Array.from({ length: 4 }, (_, idx) => (
        <Skeleton key={idx} className="h-14 w-full" />
      ))}
      <span className="sr-only">正在加载虚拟子密钥列表…</span>
    </div>
  );
}

export function KeysPage() {
  const { pollSec } = usePollInterval();
  const coarseNowMs = useCoarseNowMs();
  const calibratedNowMs = getCalibratedNowMs(coarseNowMs);

  const { data: boot } = useQuery(bootstrapQueryOptions(pollSec));
  const keysQuery = useKeysQuery(pollSec);
  const toggleMutation = useToggleKeyMutation();
  const pendingToggleIds = usePendingToggleKeyIds();

  const { filter, setQuery, setStatus, clearFilter } = useKeysFilterStore(boot?.session.userId);

  // L1 浮层退场保活状态：{ open } 与 { entityId / targetKey } 严格分离，关闭只改布尔值
  const [createOpen, setCreateOpen] = useState(false);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [editingKeyId, setEditingKeyId] = useState<string | null>(null);
  const [revokeOpen, setRevokeOpen] = useState(false);
  const [revokingKey, setRevokingKey] = useState<VirtualKeyDto | null>(null);

  const [copiedMaskId, setCopiedMaskId] = useState<string | null>(null);
  const [copiedEndpoint, setCopiedEndpoint] = useState<"openai" | "anthropic" | null>(null);
  const copyMaskTimerRef = useRef<number | null>(null);
  const copyEndpointTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyMaskTimerRef.current !== null) {
        window.clearTimeout(copyMaskTimerRef.current);
      }
      if (copyEndpointTimerRef.current !== null) {
        window.clearTimeout(copyEndpointTimerRef.current);
      }
    };
  }, []);

  const openaiBaseUrl = getDataPlaneBaseUrl();
  const anthropicBaseUrl = getAnthropicBaseUrl();

  const handleCopyEndpoint = async (protocol: "openai" | "anthropic") => {
    const targetUrl = protocol === "anthropic" ? anthropicBaseUrl : openaiBaseUrl;
    const ok = await copyText(targetUrl);
    if (ok) {
      setCopiedEndpoint(protocol);
      if (copyEndpointTimerRef.current !== null) {
        window.clearTimeout(copyEndpointTimerRef.current);
      }
      copyEndpointTimerRef.current = window.setTimeout(() => {
        setCopiedEndpoint(null);
        copyEndpointTimerRef.current = null;
      }, 1600);
      toast.success(
        protocol === "anthropic"
          ? "已复制 Claude / Anthropic 接入地址（不含 /v1）"
          : "已复制 OpenAI 兼容接入地址",
        { description: targetUrl },
      );
    } else {
      toast.error("复制接口地址失败", { description: targetUrl });
    }
  };

  const keysData = keysQuery.data;
  const allKeys = keysData?.keys ?? [];
  const showInitialSkeleton = useDelayedFlag(keysData === undefined && keysQuery.isPending, 150);

  const statusCounts = countKeysByStatus(allKeys, calibratedNowMs);
  const filtered = filterVirtualKeys(allKeys, filter, calibratedNowMs);
  const hasActiveFilter = filter.query.trim().length > 0 || filter.status !== "all";

  const handleCopyMask = async (key: VirtualKeyDto) => {
    const ok = await copyText(key.keyMask);
    if (ok) {
      setCopiedMaskId(key.id);
      if (copyMaskTimerRef.current !== null) {
        window.clearTimeout(copyMaskTimerRef.current);
      }
      copyMaskTimerRef.current = window.setTimeout(() => {
        setCopiedMaskId(null);
        copyMaskTimerRef.current = null;
      }, 1600);
      toast.success(`已复制「${key.name}」脱敏掩码`);
    } else {
      toast.error("复制掩码失败");
    }
  };

  return (
    <div className="flex flex-col gap-4">
      {/* 页头：全页唯一落日渐变主按钮 (bg-cta) */}
      <header className="flex flex-wrap items-end justify-between gap-3">
        <div className="flex min-w-0 flex-col gap-1">
          <span className="eyebrow">VIRTUAL API KEYS</span>
          <h2 className="text-xl font-semibold text-foreground">虚拟子密钥生命周期工作台</h2>
          <p className="text-sm text-muted-foreground">
            分发带独立速率限制、消费配额上限、模型白名单与过期策略的{" "}
            <code className="font-mono text-ink-2">sk-pilot-...</code> 子密钥。
          </p>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          <Button variant="cta" onClick={() => setCreateOpen(true)}>
            <PlusIcon className="size-4" />
            <span>创建子 Key</span>
          </Button>
        </div>
      </header>

      {/* 双协议网关接口地址速查条（OpenAI 兼容 + Claude 原生） */}
      <div className="surface grid gap-2.5 p-3 md:grid-cols-2">
        <div className="flex items-center justify-between gap-2 rounded-lg bg-sunken px-3 py-2 text-xs">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <Badge variant="outline" className="font-mono text-[10px]">
                OpenAI
              </Badge>
              <span className="font-medium text-foreground">Chat / Responses / Embeddings</span>
            </div>
            <code className="mt-1 block break-all font-mono text-ink-2">{openaiBaseUrl}</code>
          </div>
          <IconAction
            label="复制 OpenAI 兼容 Base URL"
            size="icon-xs"
            onClick={() => void handleCopyEndpoint("openai")}
          >
            {copiedEndpoint === "openai" ? (
              <CheckIcon className="size-3.5 text-ok" />
            ) : (
              <CopyIcon className="size-3.5" />
            )}
          </IconAction>
        </div>

        <div className="flex items-center justify-between gap-2 rounded-lg bg-sunken px-3 py-2 text-xs">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <Badge variant="outline" className="font-mono text-[10px]">
                Claude
              </Badge>
              <span className="font-medium text-foreground">Anthropic 原生（/v1/messages）</span>
            </div>
            <div className="mt-1 flex flex-wrap items-baseline gap-x-2">
              <code className="break-all font-mono text-ink-2">{anthropicBaseUrl}</code>
              <span className="text-muted-foreground">Claude Code / SDK 填根域名，不含 /v1</span>
            </div>
          </div>
          <IconAction
            label="复制 Claude / Anthropic Base URL"
            size="icon-xs"
            onClick={() => void handleCopyEndpoint("anthropic")}
          >
            {copiedEndpoint === "anthropic" ? (
              <CheckIcon className="size-3.5 text-ok" />
            ) : (
              <CopyIcon className="size-3.5" />
            )}
          </IconAction>
        </div>
      </div>

      {/* 搜索与状态分段筛选栏（常驻挂载，保证全局 '/' 快捷键在任何态下均可即时聚焦） */}
      <div className="surface flex flex-wrap items-center justify-between gap-3 p-3">
        <SearchInput
          data-search-input=""
          aria-label="按子密钥名称或掩码搜索"
          value={filter.query}
          onSearchChange={setQuery}
          placeholder="按子密钥名称、掩码或允许模型搜索（按 / 快捷聚焦）…"
          className="min-w-56 flex-1"
        />

        <div className="flex flex-wrap items-center gap-2.5">
          <ToggleGroup
            type="single"
            size="sm"
            value={filter.status}
            onValueChange={(val) => {
              if (val) setStatus(val as KeyStatusFilter);
            }}
            aria-label="子密钥状态筛选"
          >
            <ToggleGroupItem value="all" count={statusCounts.all}>
              全部
            </ToggleGroupItem>
            <ToggleGroupItem value="active" count={statusCounts.active}>
              启用中
            </ToggleGroupItem>
            <ToggleGroupItem value="disabled" count={statusCounts.disabled}>
              已停用
            </ToggleGroupItem>
            <ToggleGroupItem value="expired" count={statusCounts.expired}>
              已过期
            </ToggleGroupItem>
          </ToggleGroup>

          <div className="flex items-center gap-1.5 px-1 text-xs text-muted-foreground">
            <span>显示</span>
            <Badge variant="neutral" className="font-mono tabular-nums">
              {keysData !== undefined
                ? `${formatInteger(filtered.items.length)} / ${formatInteger(allKeys.length)}`
                : formatInteger(boot?.summary.activeKeysCount)}
            </Badge>
          </div>
        </div>
      </div>

      {/* 后台刷新局部错误提示（保留已有列表数据绝不退回骨架） */}
      {keysData !== undefined && keysQuery.isError && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-warn-soft px-4 py-3 text-xs"
        >
          <div className="flex min-w-0 items-center gap-2">
            <TriangleAlertIcon className="size-4 shrink-0 text-warn" aria-hidden="true" />
            <span className="font-medium text-warn">子密钥列表后台同步暂不可用</span>
            <span className="text-ink-2">当前展示本地最近缓存数据。</span>
          </div>
          <Button
            variant="outline"
            size="xs"
            loading={keysQuery.isFetching}
            onClick={() => void keysQuery.refetch()}
          >
            <RefreshCwIcon className="size-3" />
            <span>重试</span>
          </Button>
        </div>
      )}

      {/* 主内容四态与双空态分流 */}
      <ErrorBoundary
        fallbackRender={({ error, resetErrorBoundary }) => (
          <Panel eyebrow="RENDER GUARD" title="子密钥视图局部渲染异常" errorHighlight>
            <p className="text-sm text-err">
              {error instanceof Error ? error.message : "未知渲染异常"}
            </p>
            <div className="mt-3">
              <Button variant="outline" size="sm" onClick={resetErrorBoundary}>
                重试渲染
              </Button>
            </div>
          </Panel>
        )}
      >
        {keysData === undefined && keysQuery.isPending ? (
          showInitialSkeleton ? (
            <KeysTableSkeleton />
          ) : null
        ) : keysData === undefined && keysQuery.isError ? (
          <Panel
            eyebrow="LOAD FAILED"
            title="加载虚拟子密钥列表失败"
            description={
              keysQuery.error instanceof ApiClientError
                ? keysQuery.error.message
                : "无法连接管控面获取虚拟子密钥，请检查网络或服务状态。"
            }
            errorHighlight
          >
            <div className="flex justify-start pt-2">
              <Button
                variant="outline"
                size="sm"
                loading={keysQuery.isFetching}
                onClick={() => void keysQuery.refetch()}
              >
                <RefreshCwIcon className="size-3.5" />
                <span>重新加载</span>
              </Button>
            </div>
          </Panel>
        ) : filtered.emptyKind === "empty" ? (
          /* 首屏零数据空态 (empty) */
          <section
            data-testid="keys-empty-state"
            className="surface flex flex-col items-center justify-center gap-3 px-6 py-16 text-center"
          >
            <div className="inline-flex size-11 items-center justify-center rounded-lg bg-sunken text-muted-foreground">
              <KeyRoundIcon className="size-5" aria-hidden="true" />
            </div>
            <div className="flex max-w-md flex-col gap-1">
              <h3 className="text-base font-semibold text-foreground">尚未签发任何虚拟子 Key</h3>
              <p className="text-sm text-muted-foreground">
                为不同业务服务、评测流水线或协作开发成员签发独立子密钥，真实上游供应商凭证全程不出网关内存。
              </p>
            </div>
            <div className="pt-1">
              <Button variant="outline" onClick={() => setCreateOpen(true)}>
                <PlusIcon className="size-4" />
                <span>立即创建首个子 Key</span>
              </Button>
            </div>
          </section>
        ) : filtered.emptyKind === "filtered-empty" ? (
          /* 筛选无匹配空态 (filtered-empty) */
          <section
            data-testid="keys-filtered-empty-state"
            className="surface flex flex-col items-center justify-center gap-3 px-6 py-12 text-center"
          >
            <SearchXIcon className="size-6 text-muted-foreground" aria-hidden="true" />
            <div className="flex max-w-md flex-col gap-1">
              <h3 className="text-base font-semibold text-foreground">
                没有匹配当前筛选条件的子 Key
              </h3>
              <p className="text-xs text-muted-foreground">
                {filter.query.trim()
                  ? `未找到包含「${filter.query.trim()}」的密钥记录，请尝试其他名称、掩码或状态筛选。`
                  : "当前所选状态分类下暂无子密钥记录。"}
              </p>
            </div>
            {hasActiveFilter && (
              <Button variant="outline" size="sm" onClick={clearFilter}>
                <RotateCcwIcon className="size-3.5" />
                <span>清除筛选条件</span>
              </Button>
            )}
          </section>
        ) : (
          /* 数据就绪表格（吸顶表头 + 行内 16 格墨色/阈值 SunsetPixelMeter） */
          <div className="surface overflow-hidden">
            <div className="max-h-[calc(100dvh-16rem)] min-h-56 overflow-auto">
              <table className="w-full min-w-[58rem] border-collapse text-left text-sm">
                <thead className="sticky top-0 z-10 bg-sunken text-xs font-medium text-muted-foreground shadow-[inset_0_-1px_0_var(--border)]">
                  <tr>
                    <th scope="col" className="px-4 py-3 font-medium">
                      名称与脱敏掩码
                    </th>
                    <th scope="col" className="px-4 py-3 font-medium">
                      配额消耗 (16 格像素刻度)
                    </th>
                    <th scope="col" className="px-4 py-3 font-medium">
                      速率上限
                    </th>
                    <th scope="col" className="px-4 py-3 font-medium">
                      模型白名单
                    </th>
                    <th scope="col" className="px-4 py-3 font-medium">
                      最后使用 / 有效期
                    </th>
                    <th scope="col" className="px-4 py-3 text-right font-medium">
                      启停与操作
                    </th>
                  </tr>
                </thead>
                <tbody className="divide-y">
                  {filtered.items.map((key) => {
                    const quota = computeKeyQuotaUsage(
                      key.quotaUsedNanoUsd,
                      key.quotaLimitNanoUsd,
                    );
                    const exp = resolveKeyExpirationState(key.expiresAtMs, calibratedNowMs);
                    const primaryStatus = resolveKeyPrimaryStatus(key, calibratedNowMs);
                    const isTogglePending = pendingToggleIds.has(key.id);
                    const visibleModels = key.allowedModels.slice(0, 2);
                    const overflowModelCount = Math.max(
                      0,
                      key.allowedModels.length - visibleModels.length,
                    );

                    return (
                      <tr
                        key={key.id}
                        data-key-id={key.id}
                        className="transition-colors hover:bg-accent/50"
                      >
                        {/* 1. 名称、状态徽标与掩码 */}
                        <td className="max-w-[18rem] px-4 py-3.5 align-middle">
                          <div className="flex min-w-0 flex-col gap-1">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span
                                className="max-w-[12rem] truncate font-medium text-foreground"
                              >
                                {key.name}
                              </span>
                              <Badge variant={primaryStatus.badgeVariant} dot>
                                {primaryStatus.label}
                              </Badge>
                              <Badge variant="outline" pixel>
                                v{key.version}
                              </Badge>
                            </div>

                            <div className="flex items-center gap-1">
                              <code className="font-mono text-xs text-muted-foreground">
                                {key.keyMask}
                              </code>
                              <IconAction
                                label={
                                  copiedMaskId === key.id
                                    ? `已复制掩码 ${key.keyMask}`
                                    : `复制子密钥 ${key.name} 脱敏掩码`
                                }
                                size="icon-xs"
                                onClick={() => void handleCopyMask(key)}
                              >
                                {copiedMaskId === key.id ? (
                                  <CheckIcon className="size-3 text-ok" />
                                ) : (
                                  <CopyIcon className="size-3" />
                                )}
                              </IconAction>
                            </div>
                          </div>
                        </td>

                        {/* 2. 配额使用率：有上限渲染 16 格 SunsetPixelMeter (tone="ink" 或阈值态)，无上限显 无上限 / — */}
                        <td className="w-56 px-4 py-3.5 align-middle">
                          {quota.hasLimit ? (
                            <div className="flex max-w-44 flex-col gap-1.5">
                              <div className="flex items-baseline justify-between gap-2 font-mono text-xs tabular-nums">
                                <span className="text-foreground">
                                  {formatNanoUsd(key.quotaUsedNanoUsd)} /{" "}
                                  {formatNanoUsd(key.quotaLimitNanoUsd)}
                                </span>
                                <span className="text-muted-foreground">
                                  {quota.usedPercentLabel}
                                </span>
                              </div>
                              <SunsetPixelMeter
                                cells={16}
                                percent={quota.usedPercent}
                                tone="ink"
                                warnAt={quota.meterWarnAt}
                                lowAt={quota.meterLowAt}
                                label={`${key.name} 配额使用率`}
                                className="max-w-40"
                              />
                            </div>
                          ) : (
                            <div className="flex flex-col gap-0.5">
                              <span className="font-mono text-xs font-medium text-ink-2">
                                无上限 / —
                              </span>
                              <span className="font-mono text-xs tabular-nums text-muted-foreground">
                                已用 {formatNanoUsd(key.quotaUsedNanoUsd)}
                              </span>
                            </div>
                          )}
                        </td>

                        {/* 3. RPM 速率限制 */}
                        <td className="px-4 py-3.5 align-middle whitespace-nowrap">
                          <span className="font-mono text-sm font-medium tabular-nums text-foreground">
                            {formatInteger(key.rpmLimit)}
                          </span>{" "}
                          <span className="text-xs text-muted-foreground">RPM</span>
                        </td>

                        {/* 4. 模型白名单 */}
                        <td className="max-w-[14rem] px-4 py-3.5 align-middle">
                          {key.allowedModels.length === 0 ? (
                            <Badge variant="neutral">全部模型</Badge>
                          ) : (
                            <div className="flex flex-wrap items-center gap-1">
                              {visibleModels.map((modelId) => (
                                <Badge key={modelId} variant="outline" className="font-mono">
                                  {modelId}
                                </Badge>
                              ))}
                              {overflowModelCount > 0 && (
                                <Badge variant="neutral" className="font-mono tabular-nums">
                                  +{overflowModelCount}
                                </Badge>
                              )}
                            </div>
                          )}
                        </td>

                        {/* 5. 相对最后使用时间与到期状态 */}
                        <td className="px-4 py-3.5 align-middle whitespace-nowrap">
                          <div className="flex flex-col gap-0.5 text-xs">
                            <span className="tabular-nums text-foreground">
                              {key.lastUsedAtMs !== null
                                ? formatRelativeAge(key.lastUsedAtMs, coarseNowMs)
                                : "—"}
                            </span>
                            <span
                              className={
                                exp.isExpired
                                  ? "text-err"
                                  : exp.isExpiringSoon
                                    ? "text-warn"
                                    : "text-muted-foreground"
                              }
                            >
                              {exp.label}
                            </span>
                          </div>
                        </td>

                        {/* 6. 按目标 ID 局部忙碌启停开关、编辑与吊销 */}
                        <td className="px-4 py-3.5 text-right align-middle whitespace-nowrap">
                          <div className="inline-flex items-center justify-end gap-2">
                            <Switch
                              size="sm"
                              checked={key.enabled}
                              disabled={isTogglePending}
                              aria-label={`${key.enabled ? "停用" : "启用"}子密钥 ${key.name}`}
                              onCheckedChange={(nextEnabled) => {
                                toggleMutation.mutate({
                                  id: key.id,
                                  enabled: nextEnabled,
                                  expectedVersion: key.version,
                                  name: key.name,
                                });
                              }}
                            />

                            <Button
                              variant="outline"
                              size="xs"
                              aria-label={`编辑子密钥 ${key.name}`}
                              onClick={() => {
                                setEditingKeyId(key.id);
                                setSheetOpen(true);
                              }}
                            >
                              <SlidersHorizontalIcon className="size-3" />
                              <span>编辑</span>
                            </Button>

                            <IconAction
                              label={`吊销子密钥 ${key.name}`}
                              variant="destructive-soft"
                              size="icon-sm"
                              onClick={() => {
                                setRevokingKey(key);
                                setRevokeOpen(true);
                              }}
                            >
                              <Trash2Icon className="size-3.5" />
                            </IconAction>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          </div>
        )}
      </ErrorBoundary>

      {/* 常驻挂载浮层（开合与实体数据严格解耦保活） */}
      <CreateKeyDialog
        open={createOpen}
        onOpenChange={setCreateOpen}
        availableModels={boot?.availableModels ?? []}
      />

      <EditKeySheet
        open={sheetOpen}
        editingKeyId={editingKeyId}
        keys={keysData?.keys}
        availableModels={boot?.availableModels ?? []}
        onOpenChange={setSheetOpen}
      />

      <RevokeKeyDialog
        open={revokeOpen}
        targetKey={revokingKey}
        onOpenChange={setRevokeOpen}
      />
    </div>
  );
}
