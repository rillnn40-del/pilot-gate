import {
  ActivityIcon,
  CommandIcon,
  InfoIcon,
  KeyRoundIcon,
  MoonIcon,
  ShieldAlertIcon,
  SlidersHorizontalIcon,
  SunIcon,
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
import { Button } from "@/components/ui/button";
import {
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandShortcut,
} from "@/components/ui/command";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Panel } from "@/components/ui/panel";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { copyText, formatInteger, formatLatencyMs, formatNanoUsd } from "@/shared/format";
import type { ThemeMode } from "@/shared/theme";

import { scrollToShowcaseSection, SectionHeading, SHOWCASE_SECTIONS } from "./showcaseShared";

export interface OverlaysSectionProps {
  commandOpen: boolean;
  onCommandOpenChange: (open: boolean) => void;
  shortcutLabel: string;
  onSetThemeMode: (mode: ThemeMode) => void;
}

export function OverlaysSection({
  commandOpen,
  onCommandOpenChange,
  shortcutLabel,
  onSetThemeMode,
}: OverlaysSectionProps) {
  // 遵守 L1 浮层退场保活：开合布尔值与快照数据分离存储
  const [dialogOpen, setDialogOpen] = useState(false);
  const [alertOpen, setAlertOpen] = useState(false);
  const [alertSubmitting, setAlertSubmitting] = useState(false);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [sheetSnapshot] = useState({
    requestId: "req_01j9x8k018",
    model: "gpt-6.2-sol",
    keyMask: "sk-pilot-7f...9c1d",
    channelName: "OpenAI US-East 主力池",
    ttftMs: 115,
    durationMs: 680,
    costNanoUsd: 185_000,
  });

  const handleSimulateRevoke = () => {
    setAlertSubmitting(true);
    window.setTimeout(() => {
      setAlertSubmitting(false);
      setAlertOpen(false);
      toast.success("已吊销凭证「CI 回归评测只读低配额」");
    }, 450);
  };

  return (
    <section id="sec-06" className="flex scroll-mt-20 flex-col gap-4">
      <SectionHeading
        code="06"
        eyebrow="OVERLAYS & FEEDBACK"
        title="浮层触发器"
        description="全部浮层均可真实点开检视：无边框大阴影面板、左侧柔红警示格确认框、退场保活抽屉、顶部 14% 锚定命令面板与语义 Toast。"
      />

      <Panel eyebrow="INTERACTIVE TRIGGERS" title="点击下方按钮逐项验证打开态视觉与焦点陷阱">
        <div className="flex flex-wrap items-center gap-2.5">
          <Button variant="outline" onClick={() => setDialogOpen(true)}>
            <SlidersHorizontalIcon />
            <span>打开常规弹窗 (Dialog)</span>
          </Button>

          <Button variant="destructive-soft" onClick={() => setAlertOpen(true)}>
            <Trash2Icon />
            <span>打开危险确认框 (AlertDialog)</span>
          </Button>

          <Button variant="outline" onClick={() => setSheetOpen(true)}>
            <ActivityIcon />
            <span>打开右侧详情抽屉 (Sheet)</span>
          </Button>

          <Popover>
            <PopoverTrigger asChild>
              <Button variant="outline">
                <InfoIcon />
                <span>打开时钟校准气泡 (Popover)</span>
              </Button>
            </PopoverTrigger>
            <PopoverContent align="start" className="flex flex-col gap-2">
              <span className="eyebrow">CLOCK CALIBRATION</span>
              <p className="text-sm font-semibold text-popover-foreground">服务端单调时钟偏移校准</p>
              <p className="text-xs text-muted-foreground">
                每次响应提取 <code className="font-mono">serverNowMs</code> 计算偏移并用{" "}
                <code className="font-mono">Math.max(0, ...)</code> 钳制，消除客户端慢表导致的负秒数。
              </p>
            </PopoverContent>
          </Popover>

          <Button variant="outline" onClick={() => onCommandOpenChange(true)}>
            <CommandIcon />
            <span>打开 14% 顶锚命令面板 ({shortcutLabel})</span>
          </Button>

          <Button
            variant="secondary"
            onClick={() =>
              toast.success("兑换码核销成功", {
                description: "已向账户充入 $10.00 USD，当前可用余额 $52.80。",
              })
            }
          >
            触发成功 Toast
          </Button>

          <Button
            variant="secondary"
            onClick={() =>
              toast.error("乐观锁版本冲突 (412)", {
                description: "「主力研发网关 Key」已被其他管理员会话更新，请刷新后重试。",
              })
            }
          >
            触发错误 Toast
          </Button>
        </div>
      </Panel>

      {/* 常规 Dialog */}
      <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
        <DialogContent>
          <DialogHeader>
            <span className="eyebrow">EDIT VIRTUAL KEY</span>
            <DialogTitle>调整虚拟子 Key 配额上限</DialogTitle>
            <DialogDescription>
              修改后立即对新进入网关的数据面请求生效，在途流式响应不受影响。
            </DialogDescription>
          </DialogHeader>
          <div className="grid gap-3 py-1">
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="dlg-quota-name">凭证备注名称</Label>
              <Input id="dlg-quota-name" defaultValue="主力研发网关 Key" />
            </div>
            <div className="rounded-lg bg-sunken p-3 text-xs text-muted-foreground">
              当前乐观锁版本：<span className="font-mono text-foreground">expectedVersion = 1</span>
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setDialogOpen(false)}>
              取消
            </Button>
            <Button
              variant="cta"
              onClick={() => {
                setDialogOpen(false);
                toast.success("已更新配额上限");
              }}
            >
              保存修改
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 危险确认 AlertDialog（带跨两行 AlertDialogMedia + 提交期锁定 + 零落日按钮） */}
      <AlertDialog
        open={alertOpen}
        onOpenChange={(next) => {
          if (!alertSubmitting) setAlertOpen(next);
        }}
      >
        <AlertDialogContent lockClose={alertSubmitting}>
          <AlertDialogHeader>
            <AlertDialogMedia>
              <ShieldAlertIcon />
            </AlertDialogMedia>
            <AlertDialogTitle>确认吊销虚拟子 Key？</AlertDialogTitle>
            <AlertDialogDescription>
              将立即吊销「CI 回归评测只读低配额」（sk-pilot-22...4a2e）。吊销后所有携带该密钥的下游请求将立即返回 401，此操作无法撤销。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={alertSubmitting}>取消</AlertDialogCancel>
            <AlertDialogAction
              loading={alertSubmitting}
              onClick={(e) => {
                e.preventDefault();
                handleSimulateRevoke();
              }}
            >
              {alertSubmitting ? "正在吊销…" : "确认吊销"}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      {/* 右侧抽屉 Sheet（退场保活：关闭时仅置 sheetOpen = false，快照保留不闪空） */}
      <Sheet open={sheetOpen} onOpenChange={setSheetOpen}>
        <SheetContent side="right">
          <SheetHeader>
            <span className="eyebrow">USAGE LOG DETAIL</span>
            <div className="flex items-center gap-2">
              <SheetTitle className="font-mono text-base">{sheetSnapshot.requestId}</SheetTitle>
              <Badge variant="ok" pixel>
                200 OK
              </Badge>
            </div>
            <SheetDescription>仅记录调用元数据，严禁落库用户 Prompt 与补全正文。</SheetDescription>
          </SheetHeader>

          <dl className="grid grid-cols-2 gap-3 rounded-lg bg-sunken p-4 text-xs">
            <div>
              <dt className="text-muted-foreground">目标模型</dt>
              <dd className="mt-1 font-mono text-sm text-foreground">{sheetSnapshot.model}</dd>
            </div>
            <div>
              <dt className="text-muted-foreground">虚拟子 Key</dt>
              <dd className="mt-1 font-mono text-sm text-foreground">{sheetSnapshot.keyMask}</dd>
            </div>
            <div>
              <dt className="text-muted-foreground">命中上游渠道</dt>
              <dd className="mt-1 text-sm font-medium text-foreground">{sheetSnapshot.channelName}</dd>
            </div>
            <div>
              <dt className="text-muted-foreground">TTFT / 总耗时</dt>
              <dd className="mt-1 font-mono text-sm tabular-nums text-foreground">
                {formatLatencyMs(sheetSnapshot.ttftMs)} / {formatLatencyMs(sheetSnapshot.durationMs)}
              </dd>
            </div>
            <div className="col-span-2 border-t pt-2.5">
              <dt className="text-muted-foreground">定点向上取整扣费 (i128 nano-USD)</dt>
              <dd className="mt-1 font-mono text-base font-semibold tabular-nums text-foreground">
                {formatNanoUsd(sheetSnapshot.costNanoUsd, { maximumFractionDigits: 6 })} (
                {formatInteger(sheetSnapshot.costNanoUsd)} nano-USD)
              </dd>
            </div>
          </dl>

          <SheetFooter>
            <Button variant="outline" onClick={() => setSheetOpen(false)}>
              关闭详情
            </Button>
          </SheetFooter>
        </SheetContent>
      </Sheet>

      {/* 顶部 14% 锚定命令面板 CommandDialog */}
      <CommandDialog open={commandOpen} onOpenChange={onCommandOpenChange}>
        <CommandInput placeholder="跳转陈列区块或执行快捷动作…" />
        <CommandList>
          <CommandEmpty>没有找到匹配的命令或区块。</CommandEmpty>
          <CommandGroup heading="快速跳转陈列区块">
            {SHOWCASE_SECTIONS.map((sec) => (
              <CommandItem
                key={sec.id}
                value={`${sec.code} ${sec.label}`}
                onSelect={() => {
                  onCommandOpenChange(false);
                  scrollToShowcaseSection(sec.id);
                }}
              >
                <span className="font-pixel text-pixel text-muted-foreground">{sec.code}</span>
                <span>{sec.label}</span>
                <CommandShortcut>JUMP</CommandShortcut>
              </CommandItem>
            ))}
          </CommandGroup>
          <CommandGroup heading="主题与系统偏好">
            <CommandItem
              value="切换暖纸浅色主题 light"
              onSelect={() => {
                onSetThemeMode("light");
                onCommandOpenChange(false);
              }}
            >
              <SunIcon />
              <span>切换为暖纸浅色主题</span>
            </CommandItem>
            <CommandItem
              value="切换暖黑深色主题 dark"
              onSelect={() => {
                onSetThemeMode("dark");
                onCommandOpenChange(false);
              }}
            >
              <MoonIcon />
              <span>切换为暖黑深色主题</span>
            </CommandItem>
            <CommandItem
              value="复制网关健康检查地址 healthz"
              onSelect={() => {
                void copyText("/healthz");
                onCommandOpenChange(false);
                toast.success("已复制 /healthz 路径");
              }}
            >
              <KeyRoundIcon />
              <span>复制健康探针路径 (/healthz)</span>
            </CommandItem>
          </CommandGroup>
        </CommandList>
      </CommandDialog>
    </section>
  );
}
