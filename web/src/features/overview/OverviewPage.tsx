import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import {
  ArrowRightIcon,
  CheckIcon,
  CopyIcon,
  RefreshCwIcon,
  TriangleAlertIcon,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";

import { PixelSunset } from "@/components/motifs/PixelSunset";
import { SunsetPixelMeter } from "@/components/motifs/SunsetPixelMeter";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { AnimatedNumber, Reveal, Stagger } from "@/components/ui/motion";
import { Panel } from "@/components/ui/panel";
import { cn } from "@/lib/utils";
import { ApiClientError, getDataPlaneBaseUrl } from "@/shared/api";
import {
  copyText,
  formatInteger,
  formatNanoUsd,
  formatPercent,
} from "@/shared/format";
import { usePollInterval } from "@/shared/polling";
import { bootstrapQueryOptions } from "@/shared/queryKeys";

import { RedeemCodePanel } from "./RedeemCodePanel";
import { SpendTrendCard } from "./SpendTrendCard";
import { useWalletOverviewQuery } from "./useWalletOverview";
import { WalletLedgerTable } from "./WalletLedgerTable";
import { computeWalletRemainingMeter } from "./walletModel";

export function OverviewPage() {
  const { pollSec } = usePollInterval();
  const { data: boot } = useQuery(bootstrapQueryOptions(pollSec));
  const walletQuery = useWalletOverviewQuery();
  const [copiedUrl, setCopiedUrl] = useState(false);
  const copyUrlTimerRef = useRef<number | null>(null);
  const redeemInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    return () => {
      if (copyUrlTimerRef.current !== null) {
        window.clearTimeout(copyUrlTimerRef.current);
      }
    };
  }, []);

  const wallet = walletQuery.data;
  const summary = boot?.summary;
  const models = boot?.availableModels ?? [];
  const dataPlaneUrl = getDataPlaneBaseUrl();

  const effectiveBalanceNanoUsd = wallet?.balanceNanoUsd ?? summary?.balanceNanoUsd;
  const meterState = computeWalletRemainingMeter(
    effectiveBalanceNanoUsd,
    wallet?.totalRedeemedNanoUsd,
  );

  const handleCopyEndpoint = async () => {
    const ok = await copyText(dataPlaneUrl);
    if (ok) {
      setCopiedUrl(true);
      toast.success("已复制网关 /v1 Base URL", { description: dataPlaneUrl });
      if (copyUrlTimerRef.current !== null) {
        window.clearTimeout(copyUrlTimerRef.current);
      }
      copyUrlTimerRef.current = window.setTimeout(() => {
        copyUrlTimerRef.current = null;
        setCopiedUrl(false);
      }, 1600);
    } else {
      toast.error("复制失败，请手动选择复制地址", { description: dataPlaneUrl });
    }
  };

  const handleFocusRedeem = () => {
    const el = redeemInputRef.current;
    if (!el) return;
    const reduceMotion =
      typeof window !== "undefined" &&
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    el.scrollIntoView({ behavior: reduceMotion ? "auto" : "smooth", block: "center" });
    el.focus();
  };

  const walletErrorMsg =
    walletQuery.error instanceof ApiClientError
      ? `${walletQuery.error.message} (${walletQuery.error.code})`
      : "未能拉取最新钱包流水与趋势，请稍后重试。";

  return (
    <Stagger className="flex flex-col gap-4">
      {walletQuery.isError && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-warn-soft px-4 py-3 text-sm"
        >
          <div className="flex min-w-0 items-center gap-2.5">
            <TriangleAlertIcon className="size-4 shrink-0 text-warn" aria-hidden="true" />
            <span className="font-medium text-warn">钱包详情同步受阻</span>
            <span className="min-w-0 truncate text-ink-2">{walletErrorMsg}</span>
          </div>
          <Button
            type="button"
            variant="outline"
            size="xs"
            loading={walletQuery.isFetching}
            onClick={() => void walletQuery.refetch()}
          >
            <RefreshCwIcon />
            <span>重试拉取</span>
          </Button>
        </div>
      )}

      {/* Bento 第一组：一主（2x2）、一次（2x1）、两小（1x1 + 1x1） */}
      <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-4">
        {/* 主卡：全页唯一 44px text-hero 余额 + 唯一 PixelSunset(9,8,2) + 32 格 SunsetPixelMeter */}
        <Reveal index={0} className="md:col-span-2 xl:row-span-2">
          <section className="surface relative flex h-full flex-col gap-6 overflow-hidden p-6 sm:p-7">
            <PixelSunset
              radius={9}
              cell={8}
              gap={2}
              className="pointer-events-none absolute -top-4 -right-4 opacity-90 max-sm:hidden"
            />

            <div className="relative flex flex-col gap-1">
              <div className="flex flex-wrap items-center gap-2">
                <span className="eyebrow">WALLET BALANCE</span>
                <Badge variant="sun">主钱包</Badge>
                {meterState.level === "low" && (
                  <Badge variant="err" dot>
                    余额偏低
                  </Badge>
                )}
                {meterState.level === "warn" && (
                  <Badge variant="warn" dot>
                    注意补充
                  </Badge>
                )}
              </div>
              <h2 className="text-base font-medium text-ink-2">当前账户实时可用余额</h2>
            </div>

            <div className="relative flex items-baseline gap-2.5">
              <AnimatedNumber
                value={effectiveBalanceNanoUsd}
                resetKey={boot?.session.userId}
                format={(v) => formatNanoUsd(v)}
                className={cn(
                  "font-mono text-hero font-semibold tracking-tight",
                  meterState.level === "low"
                    ? "text-err"
                    : meterState.level === "warn"
                      ? "text-warn"
                      : "text-foreground",
                )}
              />
              <span className="text-lg font-medium text-muted-foreground">USD</span>
            </div>

            <p className="relative max-w-md text-sm text-muted-foreground">
              按实际 Token 用量精确计费，请求前实时核验可用余额，响应完成后即时扣减并更新账本。
            </p>

            <div className="relative flex flex-col gap-2">
              <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
                <span>
                  {wallet !== undefined && wallet.totalRedeemedNanoUsd <= 0
                    ? "可用余额占累计充值比例（待首次核销）"
                    : "可用余额占累计充值剩余比例"}
                </span>
                <span className="font-mono tabular-nums text-ink-2">
                  {formatPercent(meterState.remainingPercent, 1)}
                </span>
              </div>
              <SunsetPixelMeter
                percent={meterState.remainingPercent}
                cells={32}
                label="当前可用余额占累计充值剩余比例"
              />
            </div>

            <dl className="relative mt-auto grid gap-3 rounded-lg bg-sunken p-3.5 text-xs sm:grid-cols-3">
              <div>
                <dt className="text-muted-foreground">累计核销充值</dt>
                <dd className="mt-1 font-mono text-base font-semibold tabular-nums text-foreground">
                  {formatNanoUsd(wallet?.totalRedeemedNanoUsd)}
                </dd>
              </div>
              <div>
                <dt className="text-muted-foreground">近 24h 消耗</dt>
                <dd className="mt-1 font-mono text-base font-semibold tabular-nums text-foreground">
                  {formatNanoUsd(
                    wallet?.spend24hNanoUsd ?? summary?.todaySpendNanoUsd,
                    { maximumFractionDigits: 4 },
                  )}
                </dd>
              </div>
              <div>
                <dt className="text-muted-foreground">启用中子 Key</dt>
                <dd className="mt-1 font-mono text-base font-semibold tabular-nums text-foreground">
                  {formatInteger(summary?.activeKeysCount)}
                </dd>
              </div>
            </dl>
          </section>
        </Reveal>

        {/* 次卡（2x1）：兑换码核销区（承载全屏唯一落日渐变主按钮 variant="cta"） */}
        <Reveal index={1} className="scroll-mt-20 md:col-span-2">
          <RedeemCodePanel inputRef={redeemInputRef} />
        </Reveal>

        {/* 小卡 1（1x1）：可调度模型目录速览 */}
        <Reveal index={2}>
          <Panel
            eyebrow="MODEL CATALOG"
            title="活跃模型数"
            action={
              <Badge variant={models.length > 0 ? "ok" : "neutral"} dot>
                {models.length > 0 ? "可调用" : "待配置"}
              </Badge>
            }
            bodyClassName="gap-3"
          >
            <div className="font-mono text-2xl font-semibold tabular-nums text-foreground">
              {formatInteger(models.length)}
            </div>
            <p className="mt-auto truncate text-xs text-muted-foreground">
              {models.length > 0
                ? models.map((m) => m.modelId).join(" · ")
                : "暂无启用中的模型定价条目"}
            </p>
          </Panel>
        </Reveal>

        {/* 小卡 2（1x1）：上游渠道池健康速览 */}
        <Reveal index={3}>
          <Panel
            eyebrow="UPSTREAM POOL"
            title="就绪上游渠道"
            action={
              <Badge
                variant={(summary?.healthyChannelsCount ?? 0) > 0 ? "ok" : "warn"}
                dot
              >
                {(summary?.healthyChannelsCount ?? 0) > 0 ? "健康" : "无就绪渠道"}
              </Badge>
            }
            bodyClassName="gap-3"
          >
            <div className="font-mono text-2xl font-semibold tabular-nums text-foreground">
              {formatInteger(summary?.healthyChannelsCount)}
            </div>
            <p className="mt-auto text-xs text-muted-foreground">
              今日请求 {formatInteger(summary?.todayRequests)} · 首包前故障切换保护
            </p>
          </Panel>
        </Reveal>
      </div>

      {/* Bento 第二组：宽 2（左：14 日消费趋势）、窄 1（右：OpenAI 数据面接入端点） */}
      <div className="grid gap-4 xl:grid-cols-3">
        <Reveal index={4} className="xl:col-span-2">
          <SpendTrendCard
            buckets={wallet?.buckets}
            isInitialPending={walletQuery.isPending}
          />
        </Reveal>

        <Reveal index={5}>
          <Panel
            eyebrow="DATA PLANE"
            title="OpenAI SDK 兼容端点"
            description="下游应用、Codex CLI 或 Claude Code 配置此网关地址与 sk-pilot 子密钥即可直接接入。"
            bodyClassName="gap-4"
          >
            <div className="flex items-center justify-between gap-2 rounded-lg bg-sunken px-3.5 py-2.5">
              <code className="min-w-0 truncate font-mono text-sm text-foreground">
                {dataPlaneUrl}
              </code>
              <Button
                type="button"
                variant="outline"
                size="xs"
                onClick={() => void handleCopyEndpoint()}
              >
                {copiedUrl ? (
                  <>
                    <CheckIcon className="text-ok" />
                    <span>已复制</span>
                  </>
                ) : (
                  <>
                    <CopyIcon />
                    <span>复制地址</span>
                  </>
                )}
              </Button>
            </div>

            <dl className="grid grid-cols-2 gap-3 rounded-lg bg-sunken p-3 text-xs">
              <div>
                <dt className="text-muted-foreground">当前会话角色</dt>
                <dd className="mt-0.5 font-medium text-foreground">
                  {boot?.session.role === "admin" ? "系统管理员" : "标准租户"}
                </dd>
              </div>
              <div>
                <dt className="text-muted-foreground">鉴权协议</dt>
                <dd className="mt-0.5 font-mono text-foreground">Bearer sk-pilot-*</dd>
              </div>
            </dl>

            <div className="mt-auto flex flex-wrap items-center justify-between gap-2 border-t pt-3">
              {import.meta.env.DEV ? (
                <Button asChild variant="outline" size="sm">
                  <Link to="/__showcase">进入 8 区组件陈列室</Link>
                </Button>
              ) : (
                <Button asChild variant="ghost" size="sm">
                  <Link to="/playground">流式调试台</Link>
                </Button>
              )}
              <Button asChild variant="outline" size="sm">
                <Link to="/keys">
                  <span>管理虚拟子 Key</span>
                  <ArrowRightIcon />
                </Link>
              </Button>
            </div>
          </Panel>
        </Reveal>
      </div>

      {/* 第三组：全宽钱包账本流水表 */}
      <Reveal index={6}>
        <WalletLedgerTable
          ledger={wallet?.ledger}
          serverNowMs={wallet?.serverNowMs ?? boot?.serverNowMs}
          isInitialPending={walletQuery.isPending}
          onFocusRedeemInput={handleFocusRedeem}
        />
      </Reveal>
    </Stagger>
  );
}
