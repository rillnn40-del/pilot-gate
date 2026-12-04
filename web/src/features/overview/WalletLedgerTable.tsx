import { ReceiptTextIcon } from "lucide-react";
import { useState } from "react";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Panel } from "@/components/ui/panel";
import { Skeleton, useDelayedFlag } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { cn } from "@/lib/utils";
import {
  formatNanoUsd,
  formatRelativeAge,
  formatTimestamp,
} from "@/shared/format";
import { useCoarseNowMs } from "@/shared/polling";
import type { LedgerEntryDto, LedgerKind } from "@/shared/types";

import type { LedgerKindFilter } from "./walletModel";

export interface WalletLedgerTableProps {
  ledger: readonly LedgerEntryDto[] | undefined;
  serverNowMs: number | undefined;
  isInitialPending: boolean;
  onFocusRedeemInput?: () => void;
}

function renderLedgerKindBadge(kind: LedgerKind, deltaNanoUsd: number) {
  if (kind === "redeem") {
    return (
      <Badge variant="ok" dot>
        充值核销
      </Badge>
    );
  }
  if (kind === "admin_adjust") {
    return (
      <Badge variant={deltaNanoUsd >= 0 ? "ok" : "warn"} dot>
        管理员调额
      </Badge>
    );
  }
  return (
    <Badge variant="neutral" dot>
      调用扣费
    </Badge>
  );
}

export function WalletLedgerTable({
  ledger,
  serverNowMs,
  isInitialPending,
  onFocusRedeemInput,
}: WalletLedgerTableProps) {
  const [kindFilter, setKindFilter] = useState<LedgerKindFilter>("all");
  const coarseNowMs = useCoarseNowMs();
  const showSkeleton = useDelayedFlag(isInitialPending && ledger === undefined, 150);

  const items = ledger ?? [];
  const redeemCount = items.filter((i) => i.kind === "redeem").length;
  const adjustCount = items.filter((i) => i.kind === "admin_adjust").length;
  const chargeCount = items.filter((i) => i.kind === "usage_charge").length;

  const filtered =
    kindFilter === "all" ? items : items.filter((entry) => entry.kind === kindFilter);

  return (
    <Panel
      eyebrow="WALLET LEDGER"
      title="钱包账本流水"
      description="按时间倒序记录兑换码核销、管理员手动调额与每次流式/非流式模型调用的定点纳美元结算明细。"
      action={
        items.length > 0 ? (
          <ToggleGroup
            type="single"
            size="sm"
            value={kindFilter}
            onValueChange={(val) => {
              if (
                val === "all" ||
                val === "redeem" ||
                val === "admin_adjust" ||
                val === "usage_charge"
              ) {
                setKindFilter(val);
              }
            }}
            aria-label="按账本流水类型筛选"
            className="flex-wrap"
          >
            <ToggleGroupItem value="all" count={items.length}>
              全部
            </ToggleGroupItem>
            <ToggleGroupItem value="redeem" count={redeemCount}>
              充值核销
            </ToggleGroupItem>
            <ToggleGroupItem value="admin_adjust" count={adjustCount}>
              管理员调额
            </ToggleGroupItem>
            <ToggleGroupItem value="usage_charge" count={chargeCount}>
              调用扣费
            </ToggleGroupItem>
          </ToggleGroup>
        ) : undefined
      }
      bodyClassName="gap-3"
    >
      {ledger === undefined && isInitialPending ? (
        showSkeleton ? (
          <div className="flex flex-col gap-2">
            <Skeleton className="h-9 w-full" />
            <Skeleton className="h-12 w-full" />
            <Skeleton className="h-12 w-full" />
          </div>
        ) : (
          <div className="min-h-32" aria-hidden="true" />
        )
      ) : items.length === 0 ? (
        <div className="flex flex-col items-center justify-center gap-3 rounded-lg bg-sunken px-6 py-12 text-center">
          <ReceiptTextIcon className="size-6 text-muted-foreground" aria-hidden="true" />
          <div className="flex flex-col gap-1">
            <p className="text-sm font-medium text-foreground">暂无账本收支流水</p>
            <p className="max-w-md text-xs text-muted-foreground">
              核销首枚充值兑换码或使用虚拟子 Key 发起请求后，每一笔纳美元变动与变动后余额都将在此留痕。
            </p>
          </div>
          {onFocusRedeemInput && (
            <Button type="button" variant="outline" size="sm" onClick={onFocusRedeemInput}>
              前往填写兑换码
            </Button>
          )}
        </div>
      ) : filtered.length === 0 ? (
        <div className="flex flex-col items-center justify-center gap-2.5 rounded-lg bg-sunken px-6 py-10 text-center">
          <p className="text-sm font-medium text-foreground">没有符合当前类型的账本流水</p>
          <Button
            type="button"
            variant="outline"
            size="xs"
            onClick={() => setKindFilter("all")}
          >
            清除类型筛选
          </Button>
        </div>
      ) : (
        <div className="max-h-[26rem] overflow-auto rounded-lg">
          <table className="w-full min-w-[46rem] border-collapse text-left text-sm">
            <thead className="sticky top-0 z-10 bg-card text-xs font-medium text-muted-foreground shadow-[inset_0_-1px_0_var(--border)]">
              <tr>
                <th scope="col" className="py-2.5 pr-4 pl-3 font-medium">
                  发生时间
                </th>
                <th scope="col" className="px-4 py-2.5 font-medium">
                  变动类型
                </th>
                <th scope="col" className="px-4 py-2.5 text-right font-medium">
                  变动金额 (USD)
                </th>
                <th scope="col" className="px-4 py-2.5 text-right font-medium">
                  变动后余额
                </th>
                <th scope="col" className="px-4 py-2.5 font-medium">
                  关联单号
                </th>
                <th scope="col" className="py-2.5 pr-3 pl-4 font-medium">
                  备注说明
                </th>
              </tr>
            </thead>
            <tbody className="divide-y divide-border">
              {filtered.map((entry) => {
                const isPositive = entry.deltaNanoUsd > 0;
                return (
                  <tr
                    key={entry.id}
                    className="transition-colors hover:bg-accent/50"
                  >
                    <td className="py-3 pr-4 pl-3 whitespace-nowrap">
                      <div className="font-mono text-xs font-medium tabular-nums text-foreground">
                        {formatTimestamp(entry.createdAtMs, serverNowMs)}
                      </div>
                      <div className="text-xs tabular-nums text-muted-foreground">
                        {formatRelativeAge(entry.createdAtMs, coarseNowMs)}
                      </div>
                    </td>
                    <td className="px-4 py-3 whitespace-nowrap">
                      {renderLedgerKindBadge(entry.kind, entry.deltaNanoUsd)}
                    </td>
                    <td
                      className={cn(
                        "px-4 py-3 text-right font-mono font-semibold tabular-nums whitespace-nowrap",
                        isPositive ? "text-ok" : "text-foreground",
                      )}
                    >
                      {formatNanoUsd(entry.deltaNanoUsd, {
                        signed: true,
                        minimumFractionDigits: 2,
                        maximumFractionDigits: 6,
                      })}
                    </td>
                    <td className="px-4 py-3 text-right font-mono tabular-nums whitespace-nowrap text-ink-2">
                      {formatNanoUsd(entry.balanceAfterNanoUsd, {
                        minimumFractionDigits: 2,
                        maximumFractionDigits: 4,
                      })}
                    </td>
                    <td className="max-w-48 px-4 py-3">
                      {entry.refId ? (
                        <code className="block truncate font-mono text-xs text-ink-2">
                          {entry.refId}
                        </code>
                      ) : (
                        <span className="text-xs text-muted-foreground">—</span>
                      )}
                    </td>
                    <td className="max-w-64 py-3 pr-3 pl-4">
                      <span className="block truncate text-xs text-muted-foreground">
                        {entry.note || "—"}
                      </span>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </Panel>
  );
}
