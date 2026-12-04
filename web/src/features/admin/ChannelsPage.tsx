import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ArrowRightIcon,
  NetworkIcon,
  PlusIcon,
  RefreshCwIcon,
  RotateCcwIcon,
  SlidersHorizontalIcon,
  TriangleAlertIcon,
  WifiOffIcon,
} from "lucide-react";
import { useState } from "react";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { SearchInput } from "@/components/ui/input";
import { Reveal, Stagger } from "@/components/ui/motion";
import { Panel } from "@/components/ui/panel";
import { Skeleton, useDelayedFlag } from "@/components/ui/skeleton";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import {
  formatInteger,
  formatLatencyMs,
  formatRelativeAge,
  getCalibratedNowMs,
} from "@/shared/format";
import { useCoarseNowMs, usePollInterval } from "@/shared/polling";
import type { ChannelDto } from "@/shared/types";

import { AdminRoleGuard } from "./AdminRoleGuard";
import { ChannelDetailSheet } from "./channels/ChannelDetailSheet";
import { CreateChannelDialog } from "./channels/CreateChannelDialog";
import {
  type ChannelStatusFilter,
  filterChannels,
  formatCooldownSec,
  formatPriorityCode,
  summarizeChannelHealth,
  summarizeChannelsFleet,
} from "./channels/model";
import {
  adminChannelsQueryOptions,
  formatApiErrorMessage,
  useClearKeyCooldownMutation,
  usePendingChannelToggleIds,
  usePendingClearCooldownKeyIds,
  useToggleChannelMutation,
} from "./channels/queries";

const MAX_CARD_MODEL_CHIPS = 4;

function ChannelsGridSkeleton() {
  return (
    <div data-skeleton="" role="status" aria-label="正在加载上游渠道" className="grid gap-4 lg:grid-cols-2">
      {Array.from({ length: 2 }, (_, idx) => (
        <div key={idx} className="surface flex flex-col gap-4 p-5 sm:p-6">
          <div className="flex items-center justify-between gap-3">
            <Skeleton className="h-5 w-44" />
            <Skeleton className="h-5 w-20" />
          </div>
          <Skeleton className="h-4 w-64" />
          <Skeleton className="h-16 w-full rounded-lg" />
          <div className="flex items-center justify-between pt-2">
            <Skeleton className="h-4 w-28" />
            <Skeleton className="h-8 w-28" />
          </div>
        </div>
      ))}
      <span className="sr-only">正在加载上游渠道列表…</span>
    </div>
  );
}

function ChannelsWorkspace() {
  const queryClient = useQueryClient();
  const { pollSec } = usePollInterval();
  const coarseNowMs = useCoarseNowMs();
  const calibratedNowMs = getCalibratedNowMs(coarseNowMs);

  const channelsQuery = useQuery(adminChannelsQueryOptions(pollSec, queryClient));
  const toggleChannelMutation = useToggleChannelMutation();
  const pendingChannelToggleIds = usePendingChannelToggleIds();
  const clearCooldownMutation = useClearKeyCooldownMutation();
  const pendingClearKeyIds = usePendingClearCooldownKeyIds();

  // 搜索词（保留尾随空格）与健康分段筛选
  const [searchQuery, setSearchQuery] = useState("");
  const [statusFilter, setStatusFilter] = useState<ChannelStatusFilter>("all");

  // L1 浮层退场保活：开合布尔值与选中渠道 ID 严格分离存储
  const [createDialogOpen, setCreateDialogOpen] = useState(false);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [selectedChannelId, setSelectedChannelId] = useState<string | null>(null);

  const isInitialPending = channelsQuery.data === undefined && channelsQuery.isPending;
  const showDelayedSkeleton = useDelayedFlag(isInitialPending, 150);

  const channels = channelsQuery.data?.channels ?? [];
  const fleet = summarizeChannelsFleet(channels, calibratedNowMs);
  const filteredChannels = filterChannels(
    channels,
    { query: searchQuery, status: statusFilter },
    calibratedNowMs,
  );

  const healthyCleanCount = channels.filter((ch) => {
    const h = summarizeChannelHealth(ch, calibratedNowMs);
    return h.isRoutable && h.coolingKeys === 0;
  }).length;

  const openChannelDrawer = (channel: ChannelDto) => {
    setSelectedChannelId(channel.id);
    setSheetOpen(true);
  };

  return (
    <div className="flex flex-col gap-5">
        {/* 顶栏概览与全屏唯一落日渐变主按钮 CTA */}
        <Panel
          eyebrow="UPSTREAM CHANNELS & KEY POOL"
          title="上游渠道与加密号池治理"
          description="按优先级与权重编排 OpenAI 兼容及 Anthropic 原生上游端点、模型别名映射与加密号池。"
          action={
            <Button variant="cta" size="sm" onClick={() => setCreateDialogOpen(true)}>
              <PlusIcon className="size-4" />
              <span>新建上游渠道</span>
            </Button>
          }
          bodyClassName="gap-4"
        >
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex flex-wrap items-center gap-2">
              <Badge variant={fleet.routableChannels > 0 ? "ok" : "warn"} dot>
                就绪渠道 {formatInteger(fleet.routableChannels)}/{formatInteger(fleet.totalChannels)}
              </Badge>
              <Badge variant="neutral">
                健康密钥 {formatInteger(fleet.healthyKeys)}/{formatInteger(fleet.totalKeys)}
              </Badge>
              {fleet.coolingKeys > 0 && (
                <Badge variant="warn" dot>
                  冷却退避 {formatInteger(fleet.coolingKeys)} 枚
                </Badge>
              )}
            </div>

            <div className="flex w-full flex-wrap items-center gap-2.5 lg:w-auto">
              <SearchInput
                data-search-input=""
                aria-label="按渠道名称、URL、映射模型或密钥掩码搜索"
                value={searchQuery}
                onSearchChange={setSearchQuery}
                placeholder="搜索渠道、URL、模型或掩码…"
                className="w-full sm:w-64"
              />

              <ToggleGroup
                type="single"
                size="sm"
                aria-label="渠道健康状态筛选"
                value={statusFilter}
                onValueChange={(val) => {
                  if (val) setStatusFilter(val as ChannelStatusFilter);
                }}
              >
                <ToggleGroupItem value="all" count={fleet.totalChannels}>
                  全部
                </ToggleGroupItem>
                <ToggleGroupItem value="healthy" count={healthyCleanCount}>
                  健康
                </ToggleGroupItem>
                <ToggleGroupItem value="cooling" count={fleet.coolingChannels}>
                  冷却中
                </ToggleGroupItem>
                <ToggleGroupItem value="disabled" count={fleet.disabledChannels}>
                  已停用
                </ToggleGroupItem>
              </ToggleGroup>
            </div>
          </div>
        </Panel>

        {/* 有缓存但后台刷新失败时保留现有卡片，仅渲染非阻塞提示条 */}
        {channelsQuery.data !== undefined && channelsQuery.isError && (
          <div
            role="status"
            className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-warn-soft px-4 py-3 text-xs"
          >
            <div className="flex items-center gap-2">
              <TriangleAlertIcon className="size-4 shrink-0 text-warn" aria-hidden="true" />
              <span className="font-medium text-warn">后台渠道状态同步失败</span>
              <span className="text-ink-2">
                {formatApiErrorMessage(channelsQuery.error, "保留本地缓存供查阅与操作")}
              </span>
            </div>
            <Button
              variant="outline"
              size="xs"
              loading={channelsQuery.isFetching}
              onClick={() => void channelsQuery.refetch()}
            >
              <RefreshCwIcon className="size-3" />
              <span>立即重试</span>
            </Button>
          </div>
        )}

        {/* 四态分支：1. 首次无数据加载骨架 -> 2. 首次即失败 -> 3. 首屏空 -> 4. 筛选空 -> 5. 正常卡片网格 */}
        {isInitialPending ? (
          showDelayedSkeleton ? (
            <ChannelsGridSkeleton />
          ) : null
        ) : channelsQuery.data === undefined && channelsQuery.isError ? (
          <Panel
            eyebrow="LOAD FAILED"
            title="无法加载上游渠道配置"
            description="首次请求管理端渠道列表失败，请检查网络连接后重试。"
            bodyClassName="gap-4"
          >
            <div
              role="alert"
              className="flex items-start gap-2.5 rounded-lg bg-sunken p-3.5 text-xs text-ink-2"
            >
              <WifiOffIcon className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden="true" />
              <span>{formatApiErrorMessage(channelsQuery.error, "网关接口暂不可达")}</span>
            </div>
            <div className="flex justify-end">
              <Button
                variant="outline"
                size="sm"
                loading={channelsQuery.isFetching}
                onClick={() => void channelsQuery.refetch()}
              >
                <RefreshCwIcon className="size-3.5" />
                <span>重试加载</span>
              </Button>
            </div>
          </Panel>
        ) : channels.length === 0 ? (
          <Panel bodyClassName="items-center justify-center gap-3 py-14 text-center">
            <NetworkIcon className="size-7 text-muted-foreground" aria-hidden="true" />
            <div className="space-y-1">
              <h2 className="text-base font-semibold text-foreground">尚未配置任何上游渠道</h2>
              <p className="max-w-md text-xs text-muted-foreground">
                点击右上角「新建上游渠道」接入 OpenAI 兼容服务端点并添加加密号池密钥，网关即可开始按优先级选路转发。
              </p>
            </div>
          </Panel>
        ) : filteredChannels.length === 0 ? (
          <Panel bodyClassName="items-center justify-center gap-3 py-12 text-center">
            <p className="text-sm font-medium text-foreground">没有匹配当前筛选条件的上游渠道</p>
            <p className="text-xs text-muted-foreground">
              尝试调整搜索词或切换状态分段查看全部 {formatInteger(channels.length)} 个渠道。
            </p>
            <Button
              variant="outline"
              size="sm"
              onClick={() => {
                setSearchQuery("");
                setStatusFilter("all");
              }}
            >
              清除筛选条件
            </Button>
          </Panel>
        ) : (
          <Stagger className="grid gap-4 lg:grid-cols-2">
            {filteredChannels.map((channel, idx) => {
              const health = summarizeChannelHealth(channel, calibratedNowMs);
              const modelEntries = Object.entries(channel.modelMap);
              const visibleModels = modelEntries.slice(0, MAX_CARD_MODEL_CHIPS);
              const extraModelsCount = Math.max(0, modelEntries.length - MAX_CARD_MODEL_CHIPS);
              const isTogglingChannel = pendingChannelToggleIds.has(channel.id);

              const healthBadgeVariant = !channel.enabled
                ? "neutral"
                : health.healthyKeys === 0
                  ? "err"
                  : health.coolingKeys > 0
                    ? "warn"
                    : "ok";

              return (
                <Reveal key={channel.id} index={idx}>
                  <article
                    aria-label={`上游渠道 ${channel.name}`}
                    className="surface flex h-full flex-col justify-between gap-4 p-5 sm:p-6"
                  >
                    <div className="flex flex-col gap-4">
                      {/* 卡片头部：优先级像素标、权重、名称与独立启停开关 */}
                      <header className="flex items-start justify-between gap-3">
                        <div className="min-w-0 space-y-1.5">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <Badge variant={channel.priority === 1 ? "solid" : "outline"} pixel>
                              {formatPriorityCode(channel.priority)}
                            </Badge>
                            <Badge variant="outline">
                              {channel.upstreamProtocol === "anthropic" ? "Anthropic" : "OpenAI"}
                            </Badge>
                            {!channel.useOutboundProxy && (
                              <Badge variant="neutral">直连</Badge>
                            )}
                            <Badge variant="neutral">权重 {formatInteger(channel.weight)}</Badge>
                            <Badge variant={healthBadgeVariant} dot>
                              {health.healthRatioLabel}
                            </Badge>
                            {health.coolingKeys > 0 && (
                              <Badge variant="warn" dot>
                                冷却异常 {formatInteger(health.coolingKeys)}
                              </Badge>
                            )}
                          </div>

                          <h2 className="truncate text-base font-semibold text-foreground">
                            {channel.name}
                          </h2>
                          <p className="truncate font-mono text-xs text-muted-foreground">
                            {channel.baseUrl}
                          </p>
                        </div>

                        <div className="flex shrink-0 items-center gap-2">
                          <Switch
                            checked={channel.enabled}
                            disabled={isTogglingChannel}
                            aria-label={`启用渠道 ${channel.name}`}
                            onCheckedChange={(checked) =>
                              toggleChannelMutation.mutate({
                                channelId: channel.id,
                                expectedVersion: channel.version,
                                enabled: checked,
                                channelName: channel.name,
                              })
                            }
                          />
                        </div>
                      </header>

                      {/* 映射模型标签区（信息预算控制：最多显 4 枚，其余溢入抽屉） */}
                      <div className="flex flex-wrap items-center gap-1.5">
                        {visibleModels.length === 0 ? (
                          <span className="rounded-sm bg-sunken px-2 py-0.5 text-xs text-muted-foreground">
                            透传原始请求模型名
                          </span>
                        ) : (
                          <>
                            {visibleModels.map(([logical, upstream]) => (
                              <span
                                key={logical}
                                className="inline-flex max-w-full items-center gap-1 rounded-sm bg-sunken px-2 py-0.5 font-mono text-xs text-ink-2"
                              >
                                <span className="truncate">{logical}</span>
                                <ArrowRightIcon
                                  className="size-3 shrink-0 text-muted-foreground"
                                  aria-hidden="true"
                                />
                                <span className="truncate text-foreground">{upstream}</span>
                              </span>
                            ))}
                            {extraModelsCount > 0 && (
                              <Badge variant="neutral">+{formatInteger(extraModelsCount)} 项</Badge>
                            )}
                          </>
                        )}
                      </div>

                      {/* 冷却异常密钥警示条与按 Key ID 独立 pending 的「一键解封」 */}
                      {health.coolingKeyItems.length > 0 && (
                        <div className="flex flex-col gap-2 rounded-lg bg-sunken p-3">
                          <div className="flex items-center gap-1.5 text-xs font-medium text-warn">
                            <TriangleAlertIcon className="size-3.5 shrink-0" aria-hidden="true" />
                            <span>号池存在触发 429/5xx 冷却退避的上游密钥</span>
                          </div>

                          <ul className="flex flex-col gap-2">
                            {health.coolingKeyItems.map((ck) => {
                              const isClearingThisKey = pendingClearKeyIds.has(ck.id);
                              return (
                                <li
                                  key={ck.id}
                                  className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-card px-3 py-2 text-xs"
                                >
                                  <div className="min-w-0 flex-1 space-y-0.5">
                                    <div className="flex flex-wrap items-center gap-1.5">
                                      <span className="font-medium text-foreground">
                                        {ck.label || "号池密钥"}
                                      </span>
                                      <code className="font-mono text-muted-foreground">
                                        {ck.keyMask}
                                      </code>
                                      <Badge variant="warn" dot>
                                        剩余 {formatCooldownSec(ck.cooldownUntilMs, calibratedNowMs)}
                                      </Badge>
                                    </div>
                                    <p className="truncate font-mono text-muted-foreground">
                                      {ck.lastError ?? "触发自动退避保护"}
                                    </p>
                                  </div>

                                  <Button
                                    type="button"
                                    variant="outline"
                                    size="xs"
                                    loading={isClearingThisKey}
                                    onClick={() =>
                                      clearCooldownMutation.mutate({
                                        channelId: channel.id,
                                        keyId: ck.id,
                                        keyLabel: ck.label || ck.keyMask,
                                      })
                                    }
                                  >
                                    <RotateCcwIcon className="size-3" />
                                    <span>一键解封</span>
                                  </Button>
                                </li>
                              );
                            })}
                          </ul>
                        </div>
                      )}
                    </div>

                    {/* 卡片底栏：超时、版本、相对时间与打开抽屉动作 */}
                    <footer className="flex flex-wrap items-center justify-between gap-2 border-t pt-3 text-xs text-muted-foreground">
                      <span className="tabular-nums">
                        超时 {formatLatencyMs(channel.timeoutMs)} · v{channel.version} · 更新于{" "}
                        {formatRelativeAge(channel.updatedAtMs, coarseNowMs)}
                      </span>

                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        onClick={() => openChannelDrawer(channel)}
                      >
                        <SlidersHorizontalIcon className="size-3.5" />
                        <span>配置与号池 ({formatInteger(channel.keys.length)})</span>
                      </Button>
                    </footer>
                  </article>
                </Reveal>
              );
            })}
          </Stagger>
        )}

        {/* 新建上游渠道弹窗（退场保活） */}
        <CreateChannelDialog
          open={createDialogOpen}
          onOpenChange={setCreateDialogOpen}
        />

        {/* 右侧渠道与号池编辑抽屉（{ open, selectedChannelId } 分离退场保活） */}
        <ChannelDetailSheet
          open={sheetOpen}
          selectedChannelId={selectedChannelId}
          channels={channels}
          onOpenChange={setSheetOpen}
        />
      </div>
  );
}

export function ChannelsPage() {
  return (
    <AdminRoleGuard>
      <ChannelsWorkspace />
    </AdminRoleGuard>
  );
}
