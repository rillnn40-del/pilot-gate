import { CheckIcon, CopyIcon, ShieldCheckIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import {
  copyText,
  formatInteger,
  formatLatencyMs,
  formatNanoUsd,
  formatRelativeAge,
  formatTimestamp,
  resolveSiteName,
} from "@/shared/format";
import { useCoarseNowMs } from "@/shared/polling";
import type { UsageLogDto } from "@/shared/types";

import { resolveLogStatusPresentation } from "./logsModel";

export interface LogDetailSheetProps {
  open: boolean;
  /** L1 浮层退场保活快照：关闭时仅将 open 置为 false，保留快照防 200ms 退场闪空与轮询冲空。 */
  logSnapshot: UsageLogDto | null;
  onOpenChange: (nextOpen: boolean) => void;
}

export function LogDetailSheet({ open, logSnapshot, onOpenChange }: LogDetailSheetProps) {
  const coarseNowMs = useCoarseNowMs();
  const [copiedReqId, setCopiedReqId] = useState(false);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const handleCopyRequestId = async (requestId: string) => {
    const ok = await copyText(requestId);
    if (ok) {
      setCopiedReqId(true);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        setCopiedReqId(false);
        copyTimerRef.current = null;
      }, 1600);
      toast.success(`已复制请求 ID「${requestId}」`);
    } else {
      toast.error("复制请求 ID 失败");
    }
  };

  const statusMeta = logSnapshot
    ? resolveLogStatusPresentation(logSnapshot.statusCode, logSnapshot.errorCode)
    : null;
  const totalTokens = logSnapshot
    ? Math.max(0, logSnapshot.promptTokens) + Math.max(0, logSnapshot.completionTokens)
    : 0;

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent
        side="right"
        data-testid="log-detail-sheet"
        className="sm:max-w-lg"
      >
        {logSnapshot && statusMeta ? (
          <>
            <SheetHeader className="gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <span className="eyebrow">USAGE METADATA SNAPSHOT</span>
                <Badge variant={statusMeta.badgeVariant} dot pixel>
                  {statusMeta.statusLabel}
                </Badge>
                <Badge variant="outline">
                  {logSnapshot.isStream ? "SSE 流式" : "非流式"}
                </Badge>
              </div>
              <SheetTitle className="font-mono text-base break-all">
                {logSnapshot.requestId}
              </SheetTitle>
              <SheetDescription>
                发生于 {formatTimestamp(logSnapshot.createdAtMs)}（
                {formatRelativeAge(logSnapshot.createdAtMs, coarseNowMs)}）· 记录 ID{" "}
                <code className="font-mono text-ink-2">{logSnapshot.id}</code>
              </SheetDescription>
            </SheetHeader>

            {/* 隐私红线显式声明 */}
            <div className="flex items-start gap-2.5 rounded-lg bg-sunken p-3.5 text-xs text-ink-2">
              <ShieldCheckIcon className="mt-0.5 size-4 shrink-0 text-ok" aria-hidden="true" />
              <div className="flex flex-col gap-0.5">
                <span className="font-medium text-foreground">
                  网关零存储用户 Prompt 与补全正文
                </span>
                <span className="text-muted-foreground">
                  {resolveSiteName()} 严格执行隐私最小化原则，仅留存脱敏路由指标与实时扣费流水。
                </span>
              </div>
            </div>

            {/* 请求追踪与复制 */}
            <div className="flex items-center justify-between gap-2 rounded-lg bg-sunken px-3.5 py-2.5">
              <div className="flex min-w-0 flex-col gap-0.5">
                <span className="text-xs text-muted-foreground">Request ID</span>
                <code className="truncate font-mono text-xs font-medium text-foreground">
                  {logSnapshot.requestId}
                </code>
              </div>
              <Button
                variant="outline"
                size="xs"
                aria-label={
                  copiedReqId
                    ? `已复制请求 ID ${logSnapshot.requestId}`
                    : `复制请求 ID ${logSnapshot.requestId}`
                }
                onClick={() => void handleCopyRequestId(logSnapshot.requestId)}
              >
                {copiedReqId ? (
                  <CheckIcon className="size-3 text-ok" />
                ) : (
                  <CopyIcon className="size-3" />
                )}
                <span>{copiedReqId ? "已复制" : "复制 ID"}</span>
              </Button>
            </div>

            {/* 路由与鉴权脱敏元数据 */}
            <section className="flex flex-col gap-2">
              <h3 className="text-xs font-medium text-muted-foreground">路由与脱敏凭据</h3>
              <dl className="grid grid-cols-2 gap-2.5 rounded-lg bg-sunken p-3.5 text-xs">
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">请求模型</dt>
                  <dd className="font-mono font-medium text-foreground break-all">
                    {logSnapshot.model}
                  </dd>
                </div>
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">子密钥掩码</dt>
                  <dd className="font-mono text-foreground">{logSnapshot.virtualKeyMask}</dd>
                </div>
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">命中上游渠道</dt>
                  <dd className="font-medium text-foreground">
                    {logSnapshot.channelName ?? "—"}
                  </dd>
                </div>
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">故障切换次数</dt>
                  <dd className="font-mono tabular-nums text-foreground">
                    {logSnapshot.failoverAttempts > 0
                      ? `重试 ${formatInteger(logSnapshot.failoverAttempts)} 次`
                      : "0（一次命中）"}
                  </dd>
                </div>
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">归属租户 ID</dt>
                  <dd className="font-mono text-foreground">{logSnapshot.userId}</dd>
                </div>
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">错误分类码</dt>
                  <dd className="font-mono text-foreground">
                    {logSnapshot.errorCode ? (
                      <span className="text-err">{logSnapshot.errorCode}</span>
                    ) : (
                      "—"
                    )}
                  </dd>
                </div>
              </dl>
            </section>

            {/* 延迟、Token 与纳美元结算 */}
            <section className="flex flex-col gap-2">
              <div className="flex items-center justify-between gap-2">
                <h3 className="text-xs font-medium text-muted-foreground">耗时与计费明细</h3>
                {logSnapshot.isEstimatedUsage && (
                  <Badge variant="warn" dot>
                    本地估算 Token
                  </Badge>
                )}
              </div>
              <dl className="grid grid-cols-2 gap-2.5 rounded-lg bg-sunken p-3.5 text-xs">
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">首包延迟 (TTFT)</dt>
                  <dd className="font-mono text-sm font-medium tabular-nums text-foreground">
                    {formatLatencyMs(logSnapshot.ttftMs)}
                  </dd>
                </div>
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">总耗时 (Duration)</dt>
                  <dd className="font-mono text-sm font-medium tabular-nums text-foreground">
                    {formatLatencyMs(logSnapshot.durationMs)}
                  </dd>
                </div>
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">输入 Prompt Tokens</dt>
                  <dd className="font-mono tabular-nums text-foreground">
                    {formatInteger(logSnapshot.promptTokens)}
                  </dd>
                </div>
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">缓存命中 Tokens</dt>
                  <dd className="font-mono tabular-nums text-foreground">
                    {logSnapshot.cachedTokens > 0
                      ? formatInteger(logSnapshot.cachedTokens)
                      : "—"}
                  </dd>
                </div>
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">输出 Completion Tokens</dt>
                  <dd className="font-mono tabular-nums text-foreground">
                    {formatInteger(logSnapshot.completionTokens)}
                  </dd>
                </div>
                <div className="flex flex-col gap-1">
                  <dt className="text-muted-foreground">
                    总计 Token（{logSnapshot.isEstimatedUsage ? "流中断字节估算" : "上游精确回报"}）
                  </dt>
                  <dd className="font-mono font-medium tabular-nums text-foreground">
                    {formatInteger(totalTokens)}
                  </dd>
                </div>
                <div className="col-span-2 flex items-baseline justify-between border-t pt-2.5">
                  <dt className="text-muted-foreground">实扣金额（向上取整）</dt>
                  <dd className="flex flex-col items-end gap-0.5 font-mono tabular-nums">
                    <span className="text-sm font-semibold text-foreground">
                      {formatNanoUsd(logSnapshot.costNanoUsd, {
                        minimumFractionDigits: 2,
                        maximumFractionDigits: 6,
                      })}
                    </span>
                    <span className="text-xs text-muted-foreground">
                      {formatInteger(logSnapshot.costNanoUsd)} nano-USD
                    </span>
                  </dd>
                </div>
              </dl>
            </section>

            <SheetFooter>
              <Button variant="outline" size="sm" onClick={() => onOpenChange(false)}>
                完成并收起
              </Button>
            </SheetFooter>
          </>
        ) : (
          <SheetHeader>
            <SheetTitle>调用元数据详情</SheetTitle>
            <SheetDescription>选择任意调用日志行查看脱敏指标详情。</SheetDescription>
          </SheetHeader>
        )}
      </SheetContent>
    </Sheet>
  );
}
