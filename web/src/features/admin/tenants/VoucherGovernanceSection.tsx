import {
  BanIcon,
  CheckIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  CircleAlertIcon,
  CopyIcon,
  SparklesIcon,
  TicketIcon,
} from "lucide-react";
import { type FormEvent, useEffect, useRef, useState } from "react";
import { toast } from "sonner";

import { Badge } from "@/components/ui/badge";
import { Button, IconAction } from "@/components/ui/button";
import { Input, NumericDraftInput, type NumericDraftHandle } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Panel } from "@/components/ui/panel";
import { Skeleton, useDelayedFlag } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { ApiClientError } from "@/shared/api";
import {
  copyText,
  formatInteger,
  formatNanoUsd,
  formatRelativeAge,
  formatTimestamp,
  getCalibratedNowMs,
} from "@/shared/format";
import { useCoarseNowMs } from "@/shared/polling";
import type {
  AdminUserDto,
  InviteCodeDto,
  RedemptionCodeDto,
} from "@/shared/types";

import {
  computeBatchTotalNanoUsd,
  formatBatchCodesClipboardText,
  matchesVoucherStatusFilter,
  paginateItems,
  parseOptionalExpiresInDays,
  parsePositiveUsdFaceValue,
  resolveInviteLifecycle,
  resolveRedemptionLifecycle,
  type VoucherKind,
  type VoucherLifecycleState,
  type VoucherStatusFilter,
} from "./tenantModel";
import {
  useIssueInviteCodesMutation,
  useIssueRedemptionCodesMutation,
  useRevokeVoucherCode,
} from "./useAdminTenants";

export interface VoucherGovernanceSectionProps {
  inviteCodes: readonly InviteCodeDto[] | undefined;
  redemptionCodes: readonly RedemptionCodeDto[] | undefined;
  users: readonly AdminUserDto[] | undefined;
  serverNowMs: number | undefined;
  isInitialPending: boolean;
  voucherKind: VoucherKind;
  onVoucherKindChange: (kind: VoucherKind) => void;
  voucherStatusFilter: VoucherStatusFilter;
  onVoucherStatusFilterChange: (filter: VoucherStatusFilter) => void;
}

interface IssuedBatchReceipt {
  kind: VoucherKind;
  codes: ReadonlyArray<{ code: string }>;
  summaryText: string;
}

const FACE_USD_PRESETS = ["5.00", "10.00", "25.00", "100.00"] as const;

function renderLifecycleBadge(state: VoucherLifecycleState) {
  if (state === "used") {
    return (
      <Badge variant="neutral" dot>
        已核销
      </Badge>
    );
  }
  if (state === "revoked") {
    return (
      <Badge variant="err" dot>
        已作废
      </Badge>
    );
  }
  if (state === "expired") {
    return (
      <Badge variant="warn" dot>
        已过期
      </Badge>
    );
  }
  return (
    <Badge variant="ok" dot>
      未核销
    </Badge>
  );
}

export function VoucherGovernanceSection({
  inviteCodes,
  redemptionCodes,
  users,
  serverNowMs,
  isInitialPending,
  voucherKind,
  onVoucherKindChange,
  voucherStatusFilter,
  onVoucherStatusFilterChange,
}: VoucherGovernanceSectionProps) {
  const coarseNowMs = useCoarseNowMs();
  const calibratedNowMs = getCalibratedNowMs(coarseNowMs);
  const showSkeleton = useDelayedFlag(
    isInitialPending && inviteCodes === undefined && redemptionCodes === undefined,
    150,
  );

  const issueInvitesMutation = useIssueInviteCodesMutation();
  const issueRedemptionsMutation = useIssueRedemptionCodesMutation();
  const { pendingCodes: pendingRevokeCodes, revokeInvite, revokeRedemption } =
    useRevokeVoucherCode();
  const [voucherPage, setVoucherPage] = useState(1);

  const countInputRef = useRef<NumericDraftHandle>(null);
  const [count, setCount] = useState<number>(5);
  const [faceUsdDraft, setFaceUsdDraft] = useState("10.00");
  const [batchTagDraft, setBatchTagDraft] = useState("2026-Q4-BATCH");
  const [inviteNoteDraft, setInviteNoteDraft] = useState("");
  const [expiresDaysDraft, setExpiresDaysDraft] = useState("30");
  const [formError, setFormError] = useState<string | null>(null);

  const [lastBatchReceipt, setLastBatchReceipt] = useState<IssuedBatchReceipt | null>(null);
  const [copiedBulk, setCopiedBulk] = useState(false);
  const [copiedSingleCode, setCopiedSingleCode] = useState<string | null>(null);
  const copyBulkTimerRef = useRef<number | null>(null);
  const copySingleTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyBulkTimerRef.current !== null) {
        window.clearTimeout(copyBulkTimerRef.current);
      }
      if (copySingleTimerRef.current !== null) {
        window.clearTimeout(copySingleTimerRef.current);
      }
    };
  }, []);

  const isSubmitting = issueInvitesMutation.isPending || issueRedemptionsMutation.isPending;

  const userEmailById = new Map<string, string>();
  for (const u of users ?? []) {
    userEmailById.set(u.id, u.email);
  }

  const parsedFace = parsePositiveUsdFaceValue(faceUsdDraft);
  const batchTotalNanoUsd = parsedFace.ok
    ? computeBatchTotalNanoUsd(count, parsedFace.amountNanoUsd)
    : null;

  const handleIssueSubmit = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (isSubmitting) return;

    const committedCount = countInputRef.current ? countInputRef.current.commitDraft() : count;
    if (!Number.isInteger(committedCount) || committedCount < 1 || committedCount > 50) {
      setFormError("单次签发张数必须在 1 到 50 张之间。");
      return;
    }

    const parsedExpires = parseOptionalExpiresInDays(expiresDaysDraft);
    if (!parsedExpires.ok) {
      setFormError(parsedExpires.reason);
      return;
    }

    setFormError(null);

    try {
      if (voucherKind === "redemption") {
        if (!parsedFace.ok) {
          setFormError(parsedFace.reason);
          return;
        }
        const cleanTag = batchTagDraft.trim();
        const res = await issueRedemptionsMutation.mutateAsync({
          count: committedCount,
          amountNanoUsd: parsedFace.amountNanoUsd,
          ...(cleanTag ? { batchTag: cleanTag } : {}),
          ...(parsedExpires.expiresInDays !== undefined
            ? { expiresInDays: parsedExpires.expiresInDays }
            : {}),
        });
        const totalIssued = computeBatchTotalNanoUsd(res.codes.length, parsedFace.amountNanoUsd);
        const summaryText = `${res.codes.length} 张 × ${formatNanoUsd(parsedFace.amountNanoUsd)}${totalIssued !== null ? `（共 ${formatNanoUsd(totalIssued)}）` : ""}`;
        setLastBatchReceipt({
          kind: "redemption",
          codes: res.codes,
          summaryText,
        });
        toast.success(`已批量签发 ${res.codes.length} 张面额兑换码`, {
          description: summaryText,
        });
      } else {
        const cleanNote = inviteNoteDraft.trim();
        const res = await issueInvitesMutation.mutateAsync({
          count: committedCount,
          ...(cleanNote ? { note: cleanNote } : {}),
          ...(parsedExpires.expiresInDays !== undefined
            ? { expiresInDays: parsedExpires.expiresInDays }
            : {}),
        });
        const summaryText = `${res.codes.length} 张一次性开户邀请码${cleanNote ? ` · ${cleanNote}` : ""}`;
        setLastBatchReceipt({
          kind: "invite",
          codes: res.codes,
          summaryText,
        });
        toast.success(`已批量签发 ${res.codes.length} 张一次性邀请码`, {
          description: summaryText,
        });
      }
    } catch (err) {
      const msg =
        err instanceof ApiClientError
          ? `${err.message} (${err.code})`
          : "批量签发券码请求未完成，请检查网络后重试。";
      setFormError(msg);
    }
  };

  const handleCopyBulk = async () => {
    if (!lastBatchReceipt) return;
    const text = formatBatchCodesClipboardText(lastBatchReceipt.codes);
    if (!text) return;
    const ok = await copyText(text);
    if (ok) {
      setCopiedBulk(true);
      toast.success(`已复制全部 ${lastBatchReceipt.codes.length} 张新生成券码`);
      if (copyBulkTimerRef.current !== null) {
        window.clearTimeout(copyBulkTimerRef.current);
      }
      copyBulkTimerRef.current = window.setTimeout(() => {
        copyBulkTimerRef.current = null;
        setCopiedBulk(false);
      }, 1600);
    } else {
      toast.error("剪贴板写入受阻，请在下方预览框手动全选复制");
    }
  };

  const handleCopySingle = async (code: string) => {
    const ok = await copyText(code);
    if (ok) {
      setCopiedSingleCode(code);
      toast.success("已复制券码", { description: code });
      if (copySingleTimerRef.current !== null) {
        window.clearTimeout(copySingleTimerRef.current);
      }
      copySingleTimerRef.current = window.setTimeout(() => {
        copySingleTimerRef.current = null;
        setCopiedSingleCode((curr) => (curr === code ? null : curr));
      }, 1600);
    } else {
      toast.error("复制失败，请手动选中复制", { description: code });
    }
  };

  const handleRevoke = async (kind: VoucherKind, code: string) => {
    try {
      if (kind === "redemption") {
        await revokeRedemption(code);
        toast.success(`已作废兑换码 ${code}`);
      } else {
        await revokeInvite(code);
        toast.success(`已作废邀请码 ${code}`);
      }
    } catch (err) {
      const msg =
        err instanceof ApiClientError
          ? `${err.message} (${err.code})`
          : "作废券码请求未完成，请稍后重试。";
      toast.error("作废券码失败", { description: msg });
    }
  };

  const allRedemptions = redemptionCodes ?? [];
  const allInvites = inviteCodes ?? [];

  const redemptionUnusedCount = allRedemptions.filter((item) => {
    const s = resolveRedemptionLifecycle(item, calibratedNowMs);
    return s === "unused" || s === "expired";
  }).length;
  const redemptionUsedCount = allRedemptions.filter(
    (item) => resolveRedemptionLifecycle(item, calibratedNowMs) === "used",
  ).length;
  const redemptionRevokedCount = allRedemptions.filter(
    (item) => resolveRedemptionLifecycle(item, calibratedNowMs) === "revoked",
  ).length;

  const inviteUnusedCount = allInvites.filter((item) => {
    const s = resolveInviteLifecycle(item, calibratedNowMs);
    return s === "unused" || s === "expired";
  }).length;
  const inviteUsedCount = allInvites.filter(
    (item) => resolveInviteLifecycle(item, calibratedNowMs) === "used",
  ).length;
  const inviteRevokedCount = allInvites.filter(
    (item) => resolveInviteLifecycle(item, calibratedNowMs) === "revoked",
  ).length;

  const filteredRedemptions = allRedemptions.filter((item) =>
    matchesVoucherStatusFilter(resolveRedemptionLifecycle(item, calibratedNowMs), voucherStatusFilter),
  );
  const filteredInvites = allInvites.filter((item) =>
    matchesVoucherStatusFilter(resolveInviteLifecycle(item, calibratedNowMs), voucherStatusFilter),
  );

  const pagedRedemptions = paginateItems(filteredRedemptions, voucherPage, 20);
  const pagedInvites = paginateItems(filteredInvites, voucherPage, 20);
  const activePaged = voucherKind === "redemption" ? pagedRedemptions : pagedInvites;

  const activeTotalCount = voucherKind === "redemption" ? allRedemptions.length : allInvites.length;
  const activeUnusedCount =
    voucherKind === "redemption" ? redemptionUnusedCount : inviteUnusedCount;
  const activeUsedCount = voucherKind === "redemption" ? redemptionUsedCount : inviteUsedCount;
  const activeRevokedCount =
    voucherKind === "redemption" ? redemptionRevokedCount : inviteRevokedCount;
  const activeFilteredCount =
    voucherKind === "redemption" ? filteredRedemptions.length : filteredInvites.length;

  return (
    <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,25rem)_minmax(0,1fr)]">
      {/* 左栏：批量签发操作台（承载管理端视图唯一落日渐变主按钮 variant="cta"） */}
      <Panel
        eyebrow="BATCH ISSUANCE"
        title="批量签发券码"
        description="单次支持批量签发 1–50 张定额充值兑换码或一次性注册邀请码。"
        errorHighlight={Boolean(formError)}
        bodyClassName="gap-4"
      >
        <ToggleGroup
          type="single"
          size="sm"
          value={voucherKind}
          onValueChange={(val) => {
            if (val === "redemption" || val === "invite") {
              onVoucherKindChange(val);
              if (formError) setFormError(null);
            }
          }}
          aria-label="选择签发券码种类"
          className="w-full"
        >
          <ToggleGroupItem value="redemption" className="flex-1">
            面额兑换码
          </ToggleGroupItem>
          <ToggleGroupItem value="invite" className="flex-1">
            一次性邀请码
          </ToggleGroupItem>
        </ToggleGroup>

        <form onSubmit={(e) => void handleIssueSubmit(e)} noValidate className="flex flex-col gap-3.5">
          <div className="grid grid-cols-2 gap-3">
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="voucher-batch-count">签发张数 (1–50)</Label>
              <NumericDraftInput
                ref={countInputRef}
                id="voucher-batch-count"
                name="count"
                value={count}
                min={1}
                max={50}
                integer
                disabled={isSubmitting}
                onCommit={(next) => {
                  setCount(next);
                  if (formError) setFormError(null);
                }}
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="voucher-expires-days">有效天数（可选）</Label>
              <Input
                id="voucher-expires-days"
                name="expiresInDays"
                inputMode="numeric"
                autoComplete="off"
                placeholder="留空永不过期"
                value={expiresDaysDraft}
                disabled={isSubmitting}
                onChange={(e) => {
                  setExpiresDaysDraft(e.target.value);
                  if (formError) setFormError(null);
                }}
                className="font-mono tabular-nums"
              />
            </div>
          </div>

          {voucherKind === "redemption" ? (
            <>
              <div className="flex flex-col gap-1.5">
                <div className="flex items-center justify-between gap-2">
                  <Label htmlFor="voucher-face-usd">单张面额 (USD)</Label>
                  <div className="flex items-center gap-1">
                    {FACE_USD_PRESETS.map((preset) => (
                      <Button
                        key={preset}
                        type="button"
                        variant="outline"
                        size="xs"
                        disabled={isSubmitting}
                        onClick={() => {
                          setFaceUsdDraft(preset);
                          if (formError) setFormError(null);
                        }}
                        className="font-mono tabular-nums"
                      >
                        ${preset.replace(".00", "")}
                      </Button>
                    ))}
                  </div>
                </div>
                <Input
                  id="voucher-face-usd"
                  name="faceUsd"
                  inputMode="decimal"
                  autoComplete="off"
                  placeholder="例如 10.00"
                  value={faceUsdDraft}
                  disabled={isSubmitting}
                  onChange={(e) => {
                    setFaceUsdDraft(e.target.value);
                    if (formError) setFormError(null);
                  }}
                  className="font-mono tabular-nums"
                />
              </div>

              <div className="flex flex-col gap-1.5">
                <Label htmlFor="voucher-batch-tag">批次标签</Label>
                <Input
                  id="voucher-batch-tag"
                  name="batchTag"
                  autoComplete="off"
                  placeholder="例如 2026-Q4-LAUNCH"
                  value={batchTagDraft}
                  disabled={isSubmitting}
                  onChange={(e) => setBatchTagDraft(e.target.value)}
                  className="font-mono"
                />
              </div>

              <div className="flex items-center justify-between gap-2 rounded-lg bg-sunken px-3.5 py-2.5 text-xs">
                <span className="text-muted-foreground">本批次签发总面额</span>
                <span className="font-mono text-sm font-semibold tabular-nums text-foreground">
                  {batchTotalNanoUsd !== null ? formatNanoUsd(batchTotalNanoUsd) : "—"}
                </span>
              </div>
            </>
          ) : (
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="voucher-invite-note">邀请码批次备注</Label>
              <Input
                id="voucher-invite-note"
                name="inviteNote"
                autoComplete="off"
                placeholder="例如 内测研发团队第二批开户邀请"
                value={inviteNoteDraft}
                disabled={isSubmitting}
                onChange={(e) => setInviteNoteDraft(e.target.value)}
              />
            </div>
          )}

          {formError && (
            <div
              role="alert"
              className="flex items-start gap-2 rounded-lg bg-err-soft px-3 py-2 text-xs text-err"
            >
              <CircleAlertIcon className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
              <span className="min-w-0 break-words font-medium">{formError}</span>
            </div>
          )}

          {/* 管理端视图唯一落日渐变主按钮 (bg-cta + text-on-sun) */}
          <Button type="submit" variant="cta" loading={isSubmitting} className="w-full">
            <SparklesIcon />
            <span>
              {isSubmitting
                ? "正在批量签发…"
                : voucherKind === "redemption"
                  ? "批量签发兑换码"
                  : "批量签发邀请码"}
            </span>
          </Button>
        </form>

        {/* 最新签发回执与一键复制全部新生成券码 */}
        {lastBatchReceipt && (
          <div className="flex flex-col gap-2.5 rounded-lg bg-sunken p-3.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex min-w-0 flex-col gap-0.5">
                <Badge variant="ok" dot>
                  最新签发 {lastBatchReceipt.codes.length} 张
                </Badge>
                <span className="truncate text-xs text-muted-foreground">
                  {lastBatchReceipt.summaryText}
                </span>
              </div>
              <Button
                type="button"
                variant="outline"
                size="xs"
                onClick={() => void handleCopyBulk()}
              >
                {copiedBulk ? (
                  <>
                    <CheckIcon className="text-ok" />
                    <span>已复制全部</span>
                  </>
                ) : (
                  <>
                    <CopyIcon />
                    <span>一键复制全部券码</span>
                  </>
                )}
              </Button>
            </div>

            <pre className="max-h-36 overflow-y-auto rounded-md bg-code p-3 font-mono text-xs leading-relaxed text-code-ink">
              <code>{formatBatchCodesClipboardText(lastBatchReceipt.codes)}</code>
            </pre>
          </div>
        )}
      </Panel>

      {/* 右栏：券码核销状态台账列表 */}
      <Panel
        eyebrow="VOUCHER LEDGER"
        title="券码台账与核销追踪"
        description="按面额兑换码与一次性邀请码分类盘点未核销库存、核销归属租户与到期状态。"
        action={
          <ToggleGroup
            type="single"
            size="sm"
            value={voucherKind}
            onValueChange={(val) => {
              if (val === "redemption" || val === "invite") {
                onVoucherKindChange(val);
              }
            }}
            aria-label="切换查看券码台账类别"
          >
            <ToggleGroupItem value="redemption" count={allRedemptions.length}>
              面额兑换码
            </ToggleGroupItem>
            <ToggleGroupItem value="invite" count={allInvites.length}>
              一次性邀请码
            </ToggleGroupItem>
          </ToggleGroup>
        }
        bodyClassName="gap-4"
      >
        {activeTotalCount > 0 && (
          <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg bg-sunken p-3">
            <ToggleGroup
              type="single"
              size="sm"
              value={voucherStatusFilter}
              onValueChange={(val) => {
                if (
                  val === "all" ||
                  val === "unused" ||
                  val === "used" ||
                  val === "revoked"
                ) {
                  setVoucherPage(1);
                  onVoucherStatusFilterChange(val);
                }
              }}
              aria-label="按券码核销状态筛选"
            >
              <ToggleGroupItem value="all" count={activeTotalCount}>
                全部
              </ToggleGroupItem>
              <ToggleGroupItem value="unused" count={activeUnusedCount}>
                未核销
              </ToggleGroupItem>
              <ToggleGroupItem value="used" count={activeUsedCount}>
                已核销
              </ToggleGroupItem>
              <ToggleGroupItem value="revoked" count={activeRevokedCount}>
                已作废
              </ToggleGroupItem>
            </ToggleGroup>

            <span className="font-mono text-xs tabular-nums text-muted-foreground">
              显示 {formatInteger(activeFilteredCount)} / {formatInteger(activeTotalCount)}
            </span>
          </div>
        )}

        {inviteCodes === undefined && redemptionCodes === undefined && isInitialPending ? (
          showSkeleton ? (
            <div className="flex flex-col gap-2">
              <Skeleton className="h-9 w-full" />
              <Skeleton className="h-12 w-full" />
              <Skeleton className="h-12 w-full" />
            </div>
          ) : (
            <div className="min-h-36" aria-hidden="true" />
          )
        ) : activeTotalCount === 0 ? (
          <div className="flex flex-col items-center justify-center gap-2 rounded-lg bg-sunken px-6 py-12 text-center">
            <TicketIcon className="size-6 text-muted-foreground" aria-hidden="true" />
            <p className="text-sm font-medium text-foreground">
              {voucherKind === "redemption" ? "尚未签发任何面额兑换码" : "尚未签发任何一次性邀请码"}
            </p>
            <p className="max-w-md text-xs text-muted-foreground">
              使用左侧批量签发面板即可即时生成券码并一键复制分发。
            </p>
          </div>
        ) : activeFilteredCount === 0 ? (
          <div className="flex flex-col items-center justify-center gap-2.5 rounded-lg bg-sunken px-6 py-10 text-center">
            <p className="text-sm font-medium text-foreground">当前状态标签下暂无券码记录</p>
            <Button
              type="button"
              variant="outline"
              size="xs"
              onClick={() => onVoucherStatusFilterChange("all")}
            >
              查看全部状态
            </Button>
          </div>
        ) : voucherKind === "redemption" ? (
          <div className="max-h-[28rem] overflow-auto rounded-lg">
            <table className="w-full min-w-[44rem] border-collapse text-left text-sm">
              <thead className="sticky top-0 z-10 bg-card text-xs font-medium text-muted-foreground shadow-[inset_0_-1px_0_var(--border)]">
                <tr>
                  <th scope="col" className="py-2.5 pr-4 pl-3 font-medium">
                    兑换码
                  </th>
                  <th scope="col" className="px-4 py-2.5 text-right font-medium">
                    面额 (USD)
                  </th>
                  <th scope="col" className="px-4 py-2.5 font-medium">
                    批次标签
                  </th>
                  <th scope="col" className="px-4 py-2.5 font-medium">
                    状态
                  </th>
                  <th scope="col" className="px-4 py-2.5 font-medium">
                    核销归属 / 有效期
                  </th>
                  <th scope="col" className="px-4 py-2.5 font-medium">
                    签发时间
                  </th>
                  <th scope="col" className="py-2.5 pr-3 pl-4 text-right font-medium">
                    操作
                  </th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border">
                {pagedRedemptions.slice.map((item) => {
                  const lifecycle = resolveRedemptionLifecycle(item, calibratedNowMs);
                  const isCopied = copiedSingleCode === item.code;
                  const isRevoking = pendingRevokeCodes.has(`redemption:${item.code}`);
                  const redeemerDisplay = item.redeemedBy
                    ? (userEmailById.get(item.redeemedBy) ?? item.redeemedBy)
                    : null;

                  return (
                    <tr key={item.code} className="transition-colors hover:bg-accent/50">
                      <td className="py-3 pr-4 pl-3 whitespace-nowrap">
                        <div className="flex items-center gap-1.5">
                          <code className="font-mono text-xs font-medium text-foreground">
                            {item.code}
                          </code>
                          <IconAction
                            label={`复制兑换码 ${item.code}`}
                            size="icon-xs"
                            variant="ghost"
                            onClick={() => void handleCopySingle(item.code)}
                          >
                            {isCopied ? (
                              <CheckIcon className="text-ok" />
                            ) : (
                              <CopyIcon />
                            )}
                          </IconAction>
                        </div>
                      </td>
                      <td className="px-4 py-3 text-right font-mono font-semibold tabular-nums whitespace-nowrap text-foreground">
                        {formatNanoUsd(item.amountNanoUsd)}
                      </td>
                      <td className="max-w-36 px-4 py-3">
                        <span className="block truncate font-mono text-xs text-ink-2">
                          {item.batchTag || "—"}
                        </span>
                      </td>
                      <td className="px-4 py-3 whitespace-nowrap">
                        {renderLifecycleBadge(lifecycle)}
                      </td>
                      <td className="max-w-48 px-4 py-3">
                        {redeemerDisplay ? (
                          <div>
                            <div className="truncate font-mono text-xs text-foreground">
                              {redeemerDisplay}
                            </div>
                            <div className="text-xs tabular-nums text-muted-foreground">
                              {formatRelativeAge(item.redeemedAtMs, coarseNowMs)}核销
                            </div>
                          </div>
                        ) : item.expiresAtMs !== null ? (
                          <span className="font-mono text-xs tabular-nums text-muted-foreground">
                            至 {formatTimestamp(item.expiresAtMs, serverNowMs)}
                          </span>
                        ) : (
                          <span className="text-xs text-muted-foreground">长期有效</span>
                        )}
                      </td>
                      <td className="px-4 py-3 whitespace-nowrap">
                        <div className="font-mono text-xs tabular-nums text-ink-2">
                          {formatTimestamp(item.createdAtMs, serverNowMs)}
                        </div>
                        <div className="text-xs tabular-nums text-muted-foreground">
                          {formatRelativeAge(item.createdAtMs, coarseNowMs)}
                        </div>
                      </td>
                      <td className="py-3 pr-3 pl-4 text-right whitespace-nowrap">
                        {lifecycle === "unused" ? (
                          <Button
                            type="button"
                            variant="destructive-soft"
                            size="xs"
                            loading={isRevoking}
                            aria-label={`作废兑换码 ${item.code}`}
                            onClick={() => void handleRevoke("redemption", item.code)}
                          >
                            <BanIcon className="size-3" />
                            <span>{isRevoking ? "作废中…" : "作废"}</span>
                          </Button>
                        ) : (
                          <span className="text-xs text-muted-foreground">—</span>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        ) : (
          <div className="max-h-[28rem] overflow-auto rounded-lg">
            <table className="w-full min-w-[44rem] border-collapse text-left text-sm">
              <thead className="sticky top-0 z-10 bg-card text-xs font-medium text-muted-foreground shadow-[inset_0_-1px_0_var(--border)]">
                <tr>
                  <th scope="col" className="py-2.5 pr-4 pl-3 font-medium">
                    邀请码
                  </th>
                  <th scope="col" className="px-4 py-2.5 font-medium">
                    批次备注
                  </th>
                  <th scope="col" className="px-4 py-2.5 font-medium">
                    状态
                  </th>
                  <th scope="col" className="px-4 py-2.5 font-medium">
                    开户使用者 / 有效期
                  </th>
                  <th scope="col" className="px-4 py-2.5 font-medium">
                    签发时间
                  </th>
                  <th scope="col" className="py-2.5 pr-3 pl-4 text-right font-medium">
                    操作
                  </th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border">
                {pagedInvites.slice.map((item) => {
                  const lifecycle = resolveInviteLifecycle(item, calibratedNowMs);
                  const isCopied = copiedSingleCode === item.code;
                  const isRevoking = pendingRevokeCodes.has(`invite:${item.code}`);
                  const usedByDisplay = item.usedBy
                    ? (userEmailById.get(item.usedBy) ?? item.usedBy)
                    : null;

                  return (
                    <tr key={item.code} className="transition-colors hover:bg-accent/50">
                      <td className="py-3 pr-4 pl-3 whitespace-nowrap">
                        <div className="flex items-center gap-1.5">
                          <code className="font-mono text-xs font-medium text-foreground">
                            {item.code}
                          </code>
                          <IconAction
                            label={`复制邀请码 ${item.code}`}
                            size="icon-xs"
                            variant="ghost"
                            onClick={() => void handleCopySingle(item.code)}
                          >
                            {isCopied ? (
                              <CheckIcon className="text-ok" />
                            ) : (
                              <CopyIcon />
                            )}
                          </IconAction>
                        </div>
                      </td>
                      <td className="max-w-44 px-4 py-3">
                        <span className="block truncate text-xs text-ink-2">
                          {item.note || "—"}
                        </span>
                      </td>
                      <td className="px-4 py-3 whitespace-nowrap">
                        {renderLifecycleBadge(lifecycle)}
                      </td>
                      <td className="max-w-48 px-4 py-3">
                        {usedByDisplay ? (
                          <div>
                            <div className="truncate font-mono text-xs text-foreground">
                              {usedByDisplay}
                            </div>
                            <div className="text-xs tabular-nums text-muted-foreground">
                              {formatRelativeAge(item.usedAtMs, coarseNowMs)}开户
                            </div>
                          </div>
                        ) : item.expiresAtMs !== null ? (
                          <span className="font-mono text-xs tabular-nums text-muted-foreground">
                            至 {formatTimestamp(item.expiresAtMs, serverNowMs)}
                          </span>
                        ) : (
                          <span className="text-xs text-muted-foreground">长期有效</span>
                        )}
                      </td>
                      <td className="px-4 py-3 whitespace-nowrap">
                        <div className="font-mono text-xs tabular-nums text-ink-2">
                          {formatTimestamp(item.createdAtMs, serverNowMs)}
                        </div>
                        <div className="text-xs tabular-nums text-muted-foreground">
                          {formatRelativeAge(item.createdAtMs, coarseNowMs)}
                        </div>
                      </td>
                      <td className="py-3 pr-3 pl-4 text-right whitespace-nowrap">
                        {lifecycle === "unused" ? (
                          <Button
                            type="button"
                            variant="destructive-soft"
                            size="xs"
                            loading={isRevoking}
                            aria-label={`作废邀请码 ${item.code}`}
                            onClick={() => void handleRevoke("invite", item.code)}
                          >
                            <BanIcon className="size-3" />
                            <span>{isRevoking ? "作废中…" : "作废"}</span>
                          </Button>
                        ) : (
                          <span className="text-xs text-muted-foreground">—</span>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}

        {activePaged.showPagination && (
          <div
            data-testid="vouchers-pagination"
            className="flex flex-wrap items-center justify-between gap-2 border-t pt-3 text-xs text-muted-foreground"
          >
            <span className="font-mono tabular-nums">
              第 {formatInteger(activePaged.page)} / {formatInteger(activePaged.totalPages)} 页 · 共{" "}
              {formatInteger(activePaged.totalItems)} 张
            </span>
            <div className="flex items-center gap-1.5">
              <Button
                type="button"
                variant="outline"
                size="xs"
                disabled={activePaged.page <= 1}
                onClick={() => setVoucherPage(activePaged.page - 1)}
              >
                <ChevronLeftIcon className="size-3" />
                <span>上一页</span>
              </Button>
              <Button
                type="button"
                variant="outline"
                size="xs"
                disabled={activePaged.page >= activePaged.totalPages}
                onClick={() => setVoucherPage(activePaged.page + 1)}
              >
                <span>下一页</span>
                <ChevronRightIcon className="size-3" />
              </Button>
            </div>
          </div>
        )}
      </Panel>
    </div>
  );
}
