import { ArrowDownIcon, RadioIcon, ShieldCheckIcon } from "lucide-react";
import { memo, useCallback, useLayoutEffect, useRef, useState } from "react";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Panel } from "@/components/ui/panel";
import {
  formatInteger,
  formatLatencyMs,
  formatNanoUsd,
  formatTimestamp,
} from "@/shared/format";

import {
  computeScrollTopCompensation,
  isScrolledNearBottom,
  LIVE_EVENT_ROW_HEIGHT_PX,
  LIVE_RING_BUFFER_CAPACITY,
  type LiveStreamEntry,
} from "./liveModel";

export interface LiveEventFeedProps {
  entries: readonly LiveStreamEntry[];
  lastFlushEpoch: number;
  lastDroppedCount: number;
  lastAppendedCount: number;
}

const LiveEventRow = memo(function LiveEventRow({ entry }: { entry: LiveStreamEntry }) {
  const { event } = entry;
  const isError = event.statusCode >= 400;
  const isRateLimited = event.statusCode === 429;

  return (
    <li
      data-live-seq={entry.seqKey}
      style={{ height: LIVE_EVENT_ROW_HEIGHT_PX }}
      className="flex min-w-[52rem] shrink-0 items-center justify-between gap-3 overflow-hidden border-b border-border px-3.5 font-mono text-xs tabular-nums transition-colors hover:bg-accent/50"
    >
      <div className="flex min-w-0 items-center gap-3">
        <span className="w-20 shrink-0 text-muted-foreground">
          {formatTimestamp(event.createdAtMs)}
        </span>

        <Badge
          variant={isRateLimited ? "warn" : isError ? "err" : "ok"}
          dot
          pixel
          className="w-16 shrink-0 justify-center"
        >
          {event.statusCode}
        </Badge>

        <span className="w-40 shrink-0 truncate font-medium text-foreground">
          {event.model}
        </span>

        <span className="w-36 shrink-0 truncate text-muted-foreground">
          {event.virtualKeyMask}
        </span>

        <span className="w-40 shrink-0 truncate font-sans text-muted-foreground">
          {event.channelName ?? "—"}
        </span>
      </div>

      <div className="flex shrink-0 items-center gap-4">
        <span className="w-16 text-right text-foreground">
          {formatLatencyMs(event.durationMs)}
        </span>

        <span className="w-20 text-right font-medium text-foreground">
          {formatNanoUsd(event.costNanoUsd, {
            minimumFractionDigits: 2,
            maximumFractionDigits: 6,
          })}
        </span>

        <span className="w-36 truncate text-right text-muted-foreground">
          {event.requestId}
        </span>
      </div>
    </li>
  );
});

/**
 * 2,000 行环形缓冲脱敏事件流面板：
 * - 单行固定 40px 高度 + memo 隔离 + 单调唯一 seqKey（严禁下标作 key）；
 * - 距底 <= 24px 时新事件到达自动黏底跟随（只写 scrollTop，零同步布局读取）；
 * - 上翻阅读历史且头部裁掉 droppedCount 行时，在 useLayoutEffect 中精确扣除 droppedCount * 40px，视口阅读行纹丝不动。
 */
export function LiveEventFeed({
  entries,
  lastFlushEpoch,
  lastDroppedCount,
  lastAppendedCount,
}: LiveEventFeedProps) {
  const scrollBoxRef = useRef<HTMLDivElement>(null);
  const scrollTopRef = useRef(0);
  const isPinnedBottomRef = useRef(true);
  const appliedFlushEpochRef = useRef(0);
  const [isPinnedBottom, setIsPinnedBottom] = useState(true);

  const handleScroll = useCallback((e: React.UIEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    scrollTopRef.current = el.scrollTop;
    const nextPinned = isScrolledNearBottom(el.scrollTop, el.clientHeight, el.scrollHeight);
    if (nextPinned !== isPinnedBottomRef.current) {
      isPinnedBottomRef.current = nextPinned;
      setIsPinnedBottom(nextPinned);
    }
  }, []);

  const jumpToBottom = useCallback(() => {
    const el = scrollBoxRef.current;
    isPinnedBottomRef.current = true;
    setIsPinnedBottom(true);
    if (el) {
      el.scrollTop = 1_000_000_000;
    }
  }, []);

  useLayoutEffect(() => {
    if (appliedFlushEpochRef.current === lastFlushEpoch) {
      return;
    }
    appliedFlushEpochRef.current = lastFlushEpoch;

    const el = scrollBoxRef.current;
    if (!el) return;

    if (isPinnedBottomRef.current) {
      if (lastAppendedCount > 0) {
        el.scrollTop = 1_000_000_000;
      }
      return;
    }

    if (lastDroppedCount > 0) {
      const nextScrollTop = computeScrollTopCompensation({
        prevScrollTop: scrollTopRef.current,
        droppedCount: lastDroppedCount,
        rowHeightPx: LIVE_EVENT_ROW_HEIGHT_PX,
      });
      el.scrollTop = nextScrollTop;
      scrollTopRef.current = nextScrollTop;
    }
  }, [entries, lastAppendedCount, lastDroppedCount, lastFlushEpoch]);

  return (
    <Panel
      eyebrow="DESENSITIZED EVENT RING BUFFER"
      title="实时网关脱敏事件流"
      description="环形缓冲上限 2,000 条（最旧在顶、最新触底），上翻查阅历史时自动执行像素级滚动锚定。"
      action={
        <div className="flex items-center gap-2">
          {!isPinnedBottom && entries.length > 0 && (
            <Button variant="outline" size="xs" onClick={jumpToBottom}>
              <ArrowDownIcon className="size-3" />
              <span>回到底部跟随</span>
            </Button>
          )}
          <Badge variant="neutral" className="font-mono tabular-nums">
            {formatInteger(entries.length)} / {formatInteger(LIVE_RING_BUFFER_CAPACITY)}
          </Badge>
        </div>
      }
      bodyClassName="gap-3"
    >
      {entries.length === 0 ? (
        <div
          data-testid="live-events-empty-state"
          className="flex min-h-56 flex-col items-center justify-center gap-2 rounded-lg bg-sunken px-6 py-12 text-center"
        >
          <RadioIcon className="size-5 text-muted-foreground" aria-hidden="true" />
          <p className="text-sm font-medium text-foreground">正在等待实时网关请求事件…</p>
          <p className="max-w-md text-xs text-muted-foreground">
            每条完成的代理请求或调试流将经 rAF 单帧合并推送至此，零 Prompt / 补全正文采集。
          </p>
        </div>
      ) : (
        <div className="overflow-hidden rounded-lg bg-sunken">
          <div className="flex min-w-[52rem] items-center justify-between gap-3 border-b bg-sunken px-3.5 py-2 text-xs font-medium text-muted-foreground shadow-[inset_0_-1px_0_var(--border)]">
            <div className="flex items-center gap-3">
              <span className="w-20 shrink-0">时间</span>
              <span className="w-16 shrink-0 text-center">状态</span>
              <span className="w-40 shrink-0">模型</span>
              <span className="w-36 shrink-0">子密钥掩码</span>
              <span className="w-40 shrink-0">命中渠道</span>
            </div>
            <div className="flex items-center gap-4">
              <span className="w-16 text-right">总耗时</span>
              <span className="w-20 text-right">实扣金额</span>
              <span className="w-36 text-right">Request ID</span>
            </div>
          </div>

          <div
            ref={scrollBoxRef}
            role="region"
            aria-label="实时网关脱敏事件滚动区"
            tabIndex={0}
            data-testid="live-event-scroll-box"
            onScroll={handleScroll}
            className="h-80 overflow-auto focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring"
          >
            <ul aria-label="实时网关脱敏事件列表" className="m-0 list-none p-0">
              {entries.map((entry) => (
                <LiveEventRow key={entry.seqKey} entry={entry} />
              ))}
            </ul>
          </div>
        </div>
      )}

      <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
        <span className="inline-flex items-center gap-1.5">
          <ShieldCheckIcon className="size-3.5 shrink-0 text-ok" aria-hidden="true" />
          <span>网关零存储用户 Prompt 与补全正文；所有实时帧仅广播脱敏路由指标。</span>
        </span>
        <span className="font-mono tabular-nums">
          {isPinnedBottom ? "自动黏底跟随中 (<= 24px)" : "历史阅读锁定中（头部裁剪像素补偿已启用）"}
        </span>
      </div>
    </Panel>
  );
}
