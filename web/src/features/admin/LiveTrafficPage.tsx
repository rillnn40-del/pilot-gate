import { useQuery } from "@tanstack/react-query";
import {
  PauseIcon,
  PlayIcon,
  RefreshCwIcon,
  Trash2Icon,
  TriangleAlertIcon,
} from "lucide-react";
import { ErrorBoundary } from "react-error-boundary";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Panel } from "@/components/ui/panel";
import { formatInteger, formatPercent, formatTimestamp } from "@/shared/format";
import { usePollInterval } from "@/shared/polling";
import { bootstrapQueryOptions } from "@/shared/queryKeys";

import { AdminRoleGuard } from "./AdminRoleGuard";
import { LiveEventFeed } from "./live/LiveEventFeed";
import {
  LIVE_RING_BUFFER_CAPACITY,
  type LiveConnectionStatus,
  summarizeLiveWindow,
} from "./live/liveModel";
import { LiveThroughputCharts } from "./live/LiveThroughputCharts";
import { useLiveTrafficStream } from "./live/useLiveTrafficStream";

function resolveStatusBadge(status: LiveConnectionStatus): {
  variant: "ok" | "warn" | "err" | "neutral";
  label: string;
} {
  switch (status) {
    case "live":
      return { variant: "ok", label: "实时流在线 · 15s 心跳" };
    case "connecting":
      return { variant: "neutral", label: "正在握手 SSE…" };
    case "reconnecting":
      return { variant: "warn", label: "看门狗退避重连中" };
    case "paused":
      return { variant: "warn", label: "已手动暂停" };
    case "closed":
      return { variant: "neutral", label: "服务端已闭合流" };
    case "error":
      return { variant: "err", label: "连接异常" };
  }
}

function LiveTrafficDashboardInner() {
  const stream = useLiveTrafficStream(true);
  const summary = summarizeLiveWindow(stream.buckets);
  const statusBadge = resolveStatusBadge(stream.status);

  return (
    <div className="flex flex-col gap-4">
      {/* 顶栏标题与受控流开关（全屏唯一 bg-cta 主按钮为暂停/恢复实时流） */}
      <header className="flex flex-wrap items-end justify-between gap-3">
        <div className="flex min-w-0 flex-col gap-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="eyebrow">1HZ SSE TELEMETRY · 37.5S WATCHDOG · RAF BATCH</span>
            <Badge variant={statusBadge.variant} dot data-testid="live-connection-badge">
              {statusBadge.label}
            </Badge>
          </div>
          <h2 className="text-xl font-semibold text-foreground">1Hz 实时流量监控大盘</h2>
          <p className="text-sm text-muted-foreground">
            受控 SSE 单帧合并推送，后台标签页自动暂停重连循环，零强制重排整数像素监控。
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {stream.entries.length > 0 && (
            <Button variant="outline" size="sm" onClick={stream.clearBuffer}>
              <Trash2Icon className="size-3.5" />
              <span>清空事件缓冲</span>
            </Button>
          )}

          {(stream.status === "reconnecting" ||
            stream.status === "closed" ||
            stream.status === "error") && (
            <Button variant="outline" size="sm" onClick={stream.reconnectNow}>
              <RefreshCwIcon className="size-3.5" />
              <span>立即重连</span>
            </Button>
          )}

          <Button variant="cta" size="sm" onClick={stream.togglePause}>
            {stream.isPaused ? (
              <>
                <PlayIcon className="size-3.5" />
                <span>恢复实时流</span>
              </>
            ) : (
              <>
                <PauseIcon className="size-3.5" />
                <span>暂停实时流</span>
              </>
            )}
          </Button>
        </div>
      </header>

      {/* 看门狗重连或异常非阻塞横幅（保留已有 30s 图表与事件缓冲绝不闪空） */}
      {stream.errorMessage && (
        <div
          role="status"
          className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-warn-soft px-4 py-3 text-xs"
        >
          <div className="flex min-w-0 items-center gap-2">
            <TriangleAlertIcon className="size-4 shrink-0 text-warn" aria-hidden="true" />
            <span className="font-medium text-warn">{stream.errorMessage}</span>
            <span className="text-ink-2">屏幕保留断开前最近收到的快照数据供排查。</span>
          </div>
          <Button variant="outline" size="xs" onClick={stream.reconnectNow}>
            <RefreshCwIcon className="size-3" />
            <span>立即重连</span>
          </Button>
        </div>
      )}

      {/* 4 项静态等宽核心遥测指标卡（零独立 rAF 动画循环，确保 1Hz 刷新 0ms 重排） */}
      <section
        aria-label="最近 30 秒实时核心指标"
        className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4"
      >
        <div className="surface flex flex-col justify-between gap-2 p-4">
          <span className="eyebrow">CURRENT RPS</span>
          <div className="flex items-baseline gap-2 font-mono tabular-nums">
            <span className="text-2xl font-semibold text-foreground">
              {formatInteger(summary.latestRps)}
            </span>
            <span className="text-xs text-muted-foreground">req/s</span>
          </div>
          <span className="font-mono text-xs tabular-nums text-muted-foreground">
            30s 峰值 {formatInteger(summary.peakRps)} req/s
          </span>
        </div>

        <div className="surface flex flex-col justify-between gap-2 p-4">
          <span className="eyebrow">30S REQUESTS & ERRORS</span>
          <div className="flex items-baseline gap-2 font-mono tabular-nums">
            <span className="text-2xl font-semibold text-foreground">
              {formatInteger(summary.totalRequests)}
            </span>
            <span
              className={
                summary.totalErrors > 0 ? "text-xs font-medium text-err" : "text-xs text-muted-foreground"
              }
            >
              异常 {formatInteger(summary.totalErrors)} ({formatPercent(summary.errorRatePercent, 1)})
            </span>
          </div>
          <span className="text-xs text-muted-foreground">滑动 30 秒窗口累计请求</span>
        </div>

        <div className="surface flex flex-col justify-between gap-2 p-4">
          <span className="eyebrow">TOKEN VELOCITY</span>
          <div className="flex items-baseline gap-2 font-mono tabular-nums">
            <span className="text-2xl font-semibold text-foreground">
              {formatInteger(summary.latestTokensPerSec)}
            </span>
            <span className="text-xs text-muted-foreground">tok/s</span>
          </div>
          <span className="font-mono text-xs tabular-nums text-muted-foreground">
            30s 累计 {formatInteger(summary.totalTokens)} tokens
          </span>
        </div>

        <div className="surface flex flex-col justify-between gap-2 p-4">
          <span className="eyebrow">RING BUFFER & HEARTBEAT</span>
          <div className="flex items-baseline gap-2 font-mono tabular-nums">
            <span className="text-2xl font-semibold text-foreground">
              {formatInteger(stream.entries.length)}
            </span>
            <span className="text-xs text-muted-foreground">
              / {formatInteger(LIVE_RING_BUFFER_CAPACITY)} 条
            </span>
          </div>
          <span className="font-mono text-xs tabular-nums text-muted-foreground">
            已收帧 {formatInteger(stream.receivedFramesCount)} · 服务端{" "}
            {formatTimestamp(stream.lastServerNowMs)}
          </span>
        </div>
      </section>

      {/* 1Hz 零强制重排纯 SVG 像素吞吐双图 */}
      <LiveThroughputCharts buckets={stream.buckets} />

      {/* 2,000 行单调键环形缓冲与黏底/上翻像素补偿事件流 */}
      <LiveEventFeed
        entries={stream.entries}
        lastFlushEpoch={stream.lastFlushEpoch}
        lastDroppedCount={stream.lastDroppedCount}
        lastAppendedCount={stream.lastAppendedCount}
      />
    </div>
  );
}

export function LiveTrafficPage() {
  const { pollSec } = usePollInterval();
  const { data: boot } = useQuery(bootstrapQueryOptions(pollSec));

  return (
    <AdminRoleGuard>
      <ErrorBoundary
        resetKeys={[boot?.session.userId]}
        fallbackRender={({ error, resetErrorBoundary }) => (
          <Panel eyebrow="LIVE STREAM GUARD" title="实时流量监控局部异常已隔离" errorHighlight>
            <p className="text-sm text-err">
              {error instanceof Error ? error.message : "实时流量面板渲染异常"}
            </p>
            <div className="mt-3">
              <Button variant="outline" size="sm" onClick={resetErrorBoundary}>
                重新挂载实时监控
              </Button>
            </div>
          </Panel>
        )}
      >
        <LiveTrafficDashboardInner />
      </ErrorBoundary>
    </AdminRoleGuard>
  );
}
