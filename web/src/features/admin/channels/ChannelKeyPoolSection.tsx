import { useQueryClient } from "@tanstack/react-query";
import {
  KeyRoundIcon,
  PencilIcon,
  PlusIcon,
  RotateCcwIcon,
  ShieldAlertIcon,
  Trash2Icon,
} from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";

import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogMedia,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Badge } from "@/components/ui/badge";
import { Button, IconAction } from "@/components/ui/button";
import { Input, PasswordInput } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { formatInteger, formatRelativeAge, getCalibratedNowMs } from "@/shared/format";
import { useCoarseNowMs } from "@/shared/polling";
import { queryKeys } from "@/shared/queryKeys";
import type { ChannelDto, ChannelKeyDto, ListChannelsResponse } from "@/shared/types";

import { formatCooldownSec, isKeyInCooldown, summarizeChannelHealth } from "./model";
import {
  addChannelKey,
  deleteChannelKey,
  formatApiErrorMessage,
  updateChannelKey,
  useClearKeyCooldownMutation,
  usePendingChannelKeyToggleIds,
  usePendingClearCooldownKeyIds,
  useToggleChannelKeyMutation,
} from "./queries";

export interface ChannelKeyPoolSectionProps {
  channel: ChannelDto;
}

export function ChannelKeyPoolSection({ channel }: ChannelKeyPoolSectionProps) {
  const queryClient = useQueryClient();
  const coarseNowMs = useCoarseNowMs();
  const calibratedNowMs = getCalibratedNowMs(coarseNowMs);
  const health = summarizeChannelHealth(channel, calibratedNowMs);

  const toggleKeyMutation = useToggleChannelKeyMutation();
  const pendingToggleKeyIds = usePendingChannelKeyToggleIds();
  const clearCooldownMutation = useClearKeyCooldownMutation();
  const pendingClearKeyIds = usePendingClearCooldownKeyIds();

  // 新增加密密钥子表单状态（渠道切换时自动重置）
  const [trackedChannelId, setTrackedChannelId] = useState(channel.id);
  const [newLabel, setNewLabel] = useState("");
  const [newSecret, setNewSecret] = useState("");
  const [addError, setAddError] = useState<string | null>(null);
  const [isAddingKey, setIsAddingKey] = useState(false);

  // 单行编辑状态（密钥留空保持原密文不变）
  const [editingKeyId, setEditingKeyId] = useState<string | null>(null);
  const [editLabel, setEditLabel] = useState("");
  const [editSecret, setEditSecret] = useState("");
  const [savingEditKeyId, setSavingEditKeyId] = useState<string | null>(null);

  // 危险删除确认框：严格遵守 L1 退场保活（open 与 targetKey 分离）
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false);
  const [targetDeleteKey, setTargetDeleteKey] = useState<ChannelKeyDto | null>(null);
  const [isDeletingKey, setIsDeletingKey] = useState(false);

  if (channel.id !== trackedChannelId) {
    setTrackedChannelId(channel.id);
    setNewLabel("");
    setNewSecret("");
    setAddError(null);
    setEditingKeyId(null);
    setEditLabel("");
    setEditSecret("");
  }

  const handleAddKey = async (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (isAddingKey) return;
    setAddError(null);

    const trimmedSecret = newSecret.trim();
    if (!trimmedSecret) {
      setAddError("请输入需要加密入库的上游真实密钥");
      return;
    }

    setIsAddingKey(true);
    try {
      const res = await addChannelKey(channel.id, {
        label: newLabel.trim() || `号池凭证 #${channel.keys.length + 1}`,
        secret: trimmedSecret,
      });

      queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, (old) => {
        if (!old) return old;
        return {
          serverNowMs: res.serverNowMs,
          channels: old.channels.map((ch) =>
            ch.id !== channel.id ? ch : { ...ch, keys: [...ch.keys, res.key] },
          ),
        };
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminChannels });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });

      setNewLabel("");
      setNewSecret("");
      toast.success(`已加密入库密钥「${res.key.label}」（${res.key.keyMask}）`);
    } catch (err) {
      setAddError(formatApiErrorMessage(err, "添加上游密钥失败"));
    } finally {
      setIsAddingKey(false);
    }
  };

  const beginEditKey = (key: ChannelKeyDto) => {
    setEditingKeyId(key.id);
    setEditLabel(key.label);
    setEditSecret("");
  };

  const handleSaveEditKey = async (key: ChannelKeyDto) => {
    if (savingEditKeyId) return;
    const trimmedLabel = editLabel.trim() || key.label;
    const trimmedSecret = editSecret.trim();

    setSavingEditKeyId(key.id);
    try {
      const res = await updateChannelKey(channel.id, key.id, {
        label: trimmedLabel,
        ...(trimmedSecret.length > 0 ? { secret: trimmedSecret } : {}),
      });

      queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, (old) => {
        if (!old) return old;
        return {
          serverNowMs: res.serverNowMs,
          channels: old.channels.map((ch) =>
            ch.id !== channel.id
              ? ch
              : {
                  ...ch,
                  keys: ch.keys.map((k) => (k.id === res.key.id ? res.key : k)),
                },
          ),
        };
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminChannels });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });

      setEditingKeyId(null);
      setEditSecret("");
      toast.success(
        trimmedSecret.length > 0
          ? `已轮换并重新加密密钥「${res.key.label}」`
          : `已更新密钥标签「${res.key.label}」（原加密密钥保持不变）`,
      );
    } catch (err) {
      toast.error(formatApiErrorMessage(err, "更新号池密钥失败"));
    } finally {
      setSavingEditKeyId(null);
    }
  };

  const handleConfirmDeleteKey = async () => {
    if (!targetDeleteKey || isDeletingKey) return;
    setIsDeletingKey(true);
    try {
      await deleteChannelKey(channel.id, targetDeleteKey.id);
      queryClient.setQueryData<ListChannelsResponse>(queryKeys.adminChannels, (old) => {
        if (!old) return old;
        return {
          ...old,
          channels: old.channels.map((ch) =>
            ch.id !== channel.id
              ? ch
              : {
                  ...ch,
                  keys: ch.keys.filter((k) => k.id !== targetDeleteKey.id),
                },
          ),
        };
      });
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminChannels });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });

      if (editingKeyId === targetDeleteKey.id) {
        setEditingKeyId(null);
      }
      setDeleteDialogOpen(false);
      toast.success(`已移除上游密钥「${targetDeleteKey.label}」`);
    } catch (err) {
      toast.error(formatApiErrorMessage(err, "删除上游密钥失败"));
    } finally {
      setIsDeletingKey(false);
    }
  };

  return (
    <section aria-labelledby="pool-section-heading" className="flex flex-col gap-4 border-t pt-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <span className="eyebrow">ENCRYPTED KEY POOL</span>
          <h3 id="pool-section-heading" className="text-sm font-semibold text-foreground">
            AES-256-GCM 加密号池密钥 ({formatInteger(channel.keys.length)})
          </h3>
          <p className="text-xs text-muted-foreground">
            响应全程仅返回脱敏掩码，真实上游密钥永不下发至浏览器。
          </p>
        </div>

        <div className="flex items-center gap-1.5">
          <Badge variant={health.healthyKeys > 0 ? "ok" : "neutral"} dot>
            {health.healthRatioLabel}
          </Badge>
          {health.coolingKeys > 0 && (
            <Badge variant="warn" dot>
              冷却 {formatInteger(health.coolingKeys)}
            </Badge>
          )}
        </div>
      </div>

      {/* 新增加密密钥子表单 */}
      <form
        onSubmit={(e) => void handleAddKey(e)}
        className="grid gap-3 rounded-lg bg-sunken p-3.5 sm:grid-cols-[1fr_1.3fr_auto]"
      >
        <div className="flex flex-col gap-1">
          <Label htmlFor="add-pool-key-label" className="text-xs">
            密钥备注标签
          </Label>
          <Input
            id="add-pool-key-label"
            value={newLabel}
            onChange={(e) => setNewLabel(e.target.value)}
            placeholder="例如：Tier-5 备号 #3"
            disabled={isAddingKey}
            className="h-8 text-sm"
          />
        </div>

        <div className="flex flex-col gap-1">
          <Label htmlFor="add-pool-key-secret" className="text-xs">
            新上游密钥（加密入库）
          </Label>
          <PasswordInput
            id="add-pool-key-secret"
            value={newSecret}
            onChange={(e) => {
              setNewSecret(e.target.value);
              if (addError) setAddError(null);
            }}
            placeholder="sk-proj-..."
            autoComplete="off"
            spellCheck={false}
            aria-invalid={Boolean(addError)}
            aria-describedby={addError ? "add-pool-key-err" : undefined}
            disabled={isAddingKey}
            className="h-8 text-sm"
          />
        </div>

        <div className="flex items-end">
          <Button
            type="submit"
            variant="outline"
            size="sm"
            loading={isAddingKey}
            className="w-full sm:w-auto"
          >
            <PlusIcon className="size-3.5" />
            <span>添加密钥</span>
          </Button>
        </div>

        {addError && (
          <p id="add-pool-key-err" role="alert" className="text-xs text-err sm:col-span-3">
            {addError}
          </p>
        )}
      </form>

      {/* 号池密钥列表 */}
      {channel.keys.length === 0 ? (
        <div className="flex flex-col items-center justify-center gap-1.5 rounded-lg bg-sunken px-4 py-8 text-center">
          <KeyRoundIcon className="size-5 text-muted-foreground" aria-hidden="true" />
          <p className="text-sm font-medium text-foreground">当前渠道尚无上游密钥</p>
          <p className="text-xs text-muted-foreground">
            请通过上方输入框添加至少 1 把有效密钥以启用该渠道的数据面路由。
          </p>
        </div>
      ) : (
        <ul className="flex flex-col gap-2.5" aria-label="渠道号池密钥列表">
          {channel.keys.map((key) => {
            const cooling = isKeyInCooldown(key, calibratedNowMs);
            const hasAbnormalRecord =
              cooling || key.consecutiveFailures > 0 || Boolean(key.lastError);
            const isToggling = pendingToggleKeyIds.has(key.id);
            const isClearing = pendingClearKeyIds.has(key.id);
            const isSavingEdit = savingEditKeyId === key.id;
            const isKeyBusy = isToggling || isClearing || isSavingEdit;
            const isEditing = editingKeyId === key.id;

            return (
              <li
                key={key.id}
                className="flex flex-col gap-2.5 rounded-lg bg-sunken p-3.5 text-sm"
              >
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="flex min-w-0 flex-col gap-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-medium text-foreground">
                        {key.label || "未命名凭证"}
                      </span>
                      <code className="rounded bg-card px-1.5 py-0.5 font-mono text-xs text-ink-2">
                        {key.keyMask}
                      </code>
                      {!key.enabled ? (
                        <Badge variant="neutral">已停用</Badge>
                      ) : cooling ? (
                        <Badge variant="warn" dot>
                          冷却中 · 剩余 {formatCooldownSec(key.cooldownUntilMs, calibratedNowMs)}
                        </Badge>
                      ) : (
                        <Badge variant="ok" dot>
                          健康就绪
                        </Badge>
                      )}
                    </div>

                    <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
                      <span>
                        最近调用：{formatRelativeAge(key.lastUsedAtMs, coarseNowMs)}
                      </span>
                      {key.consecutiveFailures > 0 && (
                        <span className="text-warn">
                          连续失败 {formatInteger(key.consecutiveFailures)} 次
                        </span>
                      )}
                    </div>

                    {key.lastError && (
                      <p className="text-xs text-warn">
                        最近错误摘要：<span className="font-mono">{key.lastError}</span>
                      </p>
                    )}
                  </div>

                  <div className="flex shrink-0 items-center gap-1.5">
                    {hasAbnormalRecord && (
                      <Button
                        type="button"
                        variant="outline"
                        size="xs"
                        loading={isClearing}
                        disabled={isToggling || isSavingEdit}
                        onClick={() =>
                          clearCooldownMutation.mutate({
                            channelId: channel.id,
                            keyId: key.id,
                            keyLabel: key.label || key.keyMask,
                          })
                        }
                      >
                        <RotateCcwIcon className="size-3" />
                        <span>一键解封</span>
                      </Button>
                    )}

                    <Switch
                      size="sm"
                      checked={key.enabled}
                      disabled={isKeyBusy}
                      aria-label={`启用密钥 ${key.label || key.keyMask}`}
                      onCheckedChange={(checked) =>
                        toggleKeyMutation.mutate({
                          channelId: channel.id,
                          keyId: key.id,
                          enabled: checked,
                          keyLabel: key.label || key.keyMask,
                        })
                      }
                    />

                    <IconAction
                      label={`编辑密钥 ${key.label || key.keyMask}`}
                      reasonWhenDisabled="当前密钥正在同步状态，请稍候"
                      disabled={isKeyBusy}
                      size="icon-xs"
                      onClick={() => {
                        if (isEditing) {
                          setEditingKeyId(null);
                        } else {
                          beginEditKey(key);
                        }
                      }}
                    >
                      <PencilIcon />
                    </IconAction>

                    <IconAction
                      label={`删除密钥 ${key.label || key.keyMask}`}
                      reasonWhenDisabled="当前密钥正在同步状态，请稍候"
                      disabled={isKeyBusy}
                      variant="destructive-soft"
                      size="icon-xs"
                      onClick={() => {
                        setTargetDeleteKey(key);
                        setDeleteDialogOpen(true);
                      }}
                    >
                      <Trash2Icon />
                    </IconAction>
                  </div>
                </div>

                {isEditing && (
                  <div className="grid gap-3 border-t pt-3 sm:grid-cols-2">
                    <div className="flex flex-col gap-1">
                      <Label htmlFor={`edit-key-label-${key.id}`} className="text-xs">
                        更新备注标签
                      </Label>
                      <Input
                        id={`edit-key-label-${key.id}`}
                        value={editLabel}
                        onChange={(e) => setEditLabel(e.target.value)}
                        disabled={isSavingEdit}
                        className="h-8 text-sm"
                      />
                    </div>

                    <div className="flex flex-col gap-1">
                      <Label htmlFor={`edit-key-secret-${key.id}`} className="text-xs">
                        轮换上游密钥（可选）
                      </Label>
                      <PasswordInput
                        id={`edit-key-secret-${key.id}`}
                        value={editSecret}
                        onChange={(e) => setEditSecret(e.target.value)}
                        placeholder="留空则不修改已加密存储的原密钥"
                        autoComplete="off"
                        spellCheck={false}
                        disabled={isSavingEdit}
                        className="h-8 text-sm"
                      />
                    </div>

                    <div className="flex flex-wrap items-center justify-between gap-2 sm:col-span-2">
                      <span className="text-xs text-muted-foreground">
                        留空表示不修改已加密存储的原密钥（原 AES-256-GCM 密文保持不变）。
                      </span>
                      <div className="flex items-center gap-2">
                        <Button
                          type="button"
                          variant="ghost"
                          size="xs"
                          disabled={isSavingEdit}
                          onClick={() => setEditingKeyId(null)}
                        >
                          取消
                        </Button>
                        <Button
                          type="button"
                          variant="primary"
                          size="xs"
                          loading={isSavingEdit}
                          onClick={() => void handleSaveEditKey(key)}
                        >
                          保存密钥变更
                        </Button>
                      </div>
                    </div>
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}

      {/* 危险确认框：删除号池密钥（退场保活 + 提交锁定 + 零品牌主色按钮） */}
      <AlertDialog
        open={deleteDialogOpen}
        onOpenChange={(next) => {
          if (!isDeletingKey) setDeleteDialogOpen(next);
        }}
      >
        <AlertDialogContent lockClose={isDeletingKey}>
          <AlertDialogHeader>
            <AlertDialogMedia>
              <ShieldAlertIcon />
            </AlertDialogMedia>
            <AlertDialogTitle>确认移除上游号池密钥？</AlertDialogTitle>
            <AlertDialogDescription>
              将从渠道「{channel.name}」永久移除密钥「{targetDeleteKey?.label ?? "—"}」（
              <code className="font-mono">{targetDeleteKey?.keyMask ?? "—"}</code>
              ）。移除后网关将不再向该凭证分发请求，此操作不可撤销。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={isDeletingKey}>取消</AlertDialogCancel>
            <AlertDialogAction
              loading={isDeletingKey}
              onClick={(e) => {
                e.preventDefault();
                void handleConfirmDeleteKey();
              }}
            >
              {isDeletingKey ? "正在移除…" : "确认删除密钥"}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}
