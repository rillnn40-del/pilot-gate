import { RefreshCwIcon, SparklesIcon, Trash2Icon } from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";

import { ToneAvatar } from "@/components/ui/avatar";
import { Badge } from "@/components/ui/badge";
import { Button, IconAction } from "@/components/ui/button";
import { Input, NumericDraftInput, PasswordInput, SearchInput } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Panel } from "@/components/ui/panel";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";

import { SectionHeading } from "./showcaseShared";

export function ControlsFormsSection() {
  const [keyName, setKeyName] = useState("主力研发网关 Key");
  const [rpmLimit, setRpmLimit] = useState(240);
  const [selectedModel, setSelectedModel] = useState("gpt-6.2-sol");
  const [searchQuery, setSearchQuery] = useState("gpt-6.2 ");
  const [secretDraft, setSecretDraft] = useState("sk-proj-demo-secret-key-9981");
  const [noteText, setNoteText] = useState("仅允许研发测试集群调用，单日预算上限 $10.00。");
  const [streamEnabled, setStreamEnabled] = useState(true);
  const [autoFailover, setAutoFailover] = useState(true);
  const [statusSegment, setStatusSegment] = useState("all");

  return (
    <>
      {/* ==================== 03 按钮全矩阵 ==================== */}
      <section id="sec-03" className="flex scroll-mt-20 flex-col gap-4">
        <SectionHeading
          code="03"
          eyebrow="ACTION HIERARCHY"
          title="按钮全矩阵"
          description="全站主操作仅 cta 落日渐变配墨色字（业务视图每屏至多 1 个，此处为陈列页全变体矩阵检视），含加载态与禁用原因键盘可达包装。"
        />

        <Panel
          eyebrow="VARIANTS · SIZES · STATES"
          title="8 种语义变体 × 4 档尺寸 × 纯图标动作守卫"
          bodyClassName="gap-5"
        >
          <div>
            <p className="mb-2.5 text-xs font-medium text-muted-foreground">语义变体（默认高度 36px）</p>
            <div className="flex flex-wrap items-center gap-2.5">
              <Button variant="cta">
                <SparklesIcon />
                <span>创建虚拟子 Key (CTA)</span>
              </Button>
              <Button variant="primary">反色主按钮 (Primary)</Button>
              <Button variant="secondary">次级凹面 (Secondary)</Button>
              <Button variant="outline">描边操作 (Outline)</Button>
              <Button variant="ghost">幽灵按钮 (Ghost)</Button>
              <Button variant="destructive">吊销凭证 (Destructive)</Button>
              <Button variant="destructive-soft">停止生成 (Soft Err)</Button>
              <Button variant="link">查看接口契约文档</Button>
            </div>
          </div>

          <div className="grid gap-4 border-t pt-4 md:grid-cols-2">
            <div>
              <p className="mb-2.5 text-xs font-medium text-muted-foreground">
                4 档高度阶梯（24px xs / 32px sm / 36px default / 44px lg）
              </p>
              <div className="flex flex-wrap items-center gap-2.5">
                <Button variant="outline" size="xs">
                  超小 XS (24px)
                </Button>
                <Button variant="outline" size="sm">
                  工具栏 SM (32px)
                </Button>
                <Button variant="outline" size="default">
                  标准 Default (36px)
                </Button>
                <Button variant="outline" size="lg">
                  主表单 LG (44px)
                </Button>
              </div>
            </div>

            <div>
              <p className="mb-2.5 text-xs font-medium text-muted-foreground">
                加载态、禁用态与禁用原因键盘 Tab 可达（IconAction）
              </p>
              <div className="flex flex-wrap items-center gap-2.5">
                <Button variant="outline" loading>
                  正在核销兑换码…
                </Button>
                <Button variant="secondary" disabled>
                  无未保存改动
                </Button>
                <IconAction label="立即刷新渠道健康度" onClick={() => toast.info("已触发状态同步")}>
                  <RefreshCwIcon />
                </IconAction>
                <IconAction
                  label="删除最后一个启用中的子 Key"
                  reasonWhenDisabled="生产保护策略要求至少保留 1 个启用凭证"
                  disabled
                  variant="destructive-soft"
                >
                  <Trash2Icon />
                </IconAction>
                <span className="text-xs text-muted-foreground">
                  ← 按 Tab 聚焦右侧禁用删除键可读取原因
                </span>
              </div>
            </div>
          </div>
        </Panel>
      </section>

      {/* ==================== 04 徽标与标签 ==================== */}
      <section id="sec-04" className="flex scroll-mt-20 flex-col gap-4">
        <SectionHeading
          code="04"
          eyebrow="BADGES & AVATARS"
          title="徽标与 5 色令牌头像"
          description="状态点统一为 6px 直角方块，状态码采用 11px 像素等宽字；实体头像由种子稳定映射至落日五色令牌。"
        />

        <div className="grid gap-4 lg:grid-cols-2">
          <Panel eyebrow="BADGE VARIANTS" title="状态方点徽标与像素状态码" bodyClassName="gap-4">
            <div className="flex flex-wrap items-center gap-2">
              <Badge variant="ok" dot>
                运行健康
              </Badge>
              <Badge variant="warn" dot>
                冷却退避中
              </Badge>
              <Badge variant="err" dot>
                连续失败熔断
              </Badge>
              <Badge variant="neutral">默认中性</Badge>
              <Badge variant="outline">描边标签</Badge>
              <Badge variant="solid">ADMIN</Badge>
              <Badge variant="sun">主力 P1</Badge>
            </div>

            <div className="flex flex-wrap items-center gap-2 rounded-lg bg-sunken p-3.5">
              <span className="mr-1 text-xs text-muted-foreground">HTTP / 协议像素徽标：</span>
              <Badge variant="ok" pixel>
                200 OK
              </Badge>
              <Badge variant="warn" pixel>
                429 RATE_LIMIT
              </Badge>
              <Badge variant="err" pixel>
                502 UPSTREAM
              </Badge>
              <Badge variant="outline" pixel>
                412 STALE_VER
              </Badge>
              <Badge variant="neutral" pixel>
                SSE STREAM
              </Badge>
            </div>
          </Panel>

          <Panel eyebrow="TONE AVATARS" title="5 色确定性方形头像 (--color-avatar-1..5)">
            <div className="flex flex-wrap items-center gap-4">
              {[
                { id: "seed-1", name: "Admin Root", role: "系统管理员" },
                { id: "seed-2", name: "Alice Chen", role: "算法平台组" },
                { id: "seed-3", name: "Bob Wang", role: "客户端团队" },
                { id: "seed-4", name: "Clara Lin", role: "评测流水线" },
                { id: "seed-5", name: "David Zhao", role: "外部合作租户" },
              ].map((person, index) => (
                <div
                  key={person.id}
                  className="flex items-center gap-2.5 rounded-lg bg-sunken px-3 py-2"
                >
                  <ToneAvatar name={person.name} seed={`avatar-tone-${index}`} size={36} />
                  <div className="min-w-0">
                    <p className="truncate text-sm font-medium text-foreground">{person.name}</p>
                    <p className="text-xs text-muted-foreground">{person.role}</p>
                  </div>
                </div>
              ))}
            </div>
          </Panel>
        </div>
      </section>

      {/* ==================== 05 表单控件 ==================== */}
      <section id="sec-05" className="flex scroll-mt-20 flex-col gap-4">
        <SectionHeading
          code="05"
          eyebrow="FORMS & MICRO-INTERACTIONS"
          title="表单控件与 L2 低阻力输入工艺"
          description="深色底面自动切为 bg-sunken 凸显边界，内置半输入数字草稿防回弹、中文 IME 搜索防抖锁与脏表单三联反馈。"
        />

        <Panel
          eyebrow="CONTROLS"
          title="输入框、选择器、墨色开关与分段筛选"
          action={
            <Badge variant="warn" aria-live="polite" dot>
              未保存 1 项
            </Badge>
          }
          bodyClassName="gap-5"
        >
          <div className="grid gap-4 md:grid-cols-2 lg:grid-cols-3">
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sc-key-name">
                虚拟子 Key 名称
                <span aria-hidden="true" className="size-1.5 bg-sun-3" />
                <span className="sr-only">（已修改）</span>
              </Label>
              <Input
                id="sc-key-name"
                value={keyName}
                onChange={(e) => setKeyName(e.target.value)}
                placeholder="例如：生产集群网关凭证"
              />
              <span className="text-xs text-muted-foreground">窄屏自动 16px 防 iOS 聚焦放大，桌面 14px</span>
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sc-rpm-draft">RPM 速率限制（半输入安全草稿 1–10000）</Label>
              <NumericDraftInput
                id="sc-rpm-draft"
                value={rpmLimit}
                min={1}
                max={10_000}
                onCommit={setRpmLimit}
              />
              <span className="text-xs text-muted-foreground">
                全选删空不会弹回 1；失焦已提交值：<code className="font-mono">{rpmLimit}</code>
              </span>
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sc-model-select">默认允许模型（Radix Select）</Label>
              <Select value={selectedModel} onValueChange={setSelectedModel}>
                <SelectTrigger id="sc-model-select" aria-label="选择默认允许模型">
                  <SelectValue placeholder="选择模型" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="gpt-6.2-astra">GPT-6.2 Astra ($8.00 / $40.00)</SelectItem>
                  <SelectItem value="gpt-6.2-sol">GPT-6.2 Sol ($2.00 / $10.00)</SelectItem>
                  <SelectItem value="claude-opus-5-5">Claude Opus 5.5 ($4.00 / $20.00)</SelectItem>
                  <SelectItem value="deepseek-v4-pro">DeepSeek V4 Pro ($1.32 / $3.96)</SelectItem>
                </SelectContent>
              </Select>
              <span className="text-xs text-muted-foreground">选中项采用品牌文字色对勾</span>
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sc-secret-input">上游渠道真实密钥（显隐切换）</Label>
              <PasswordInput
                id="sc-secret-input"
                autoComplete="off"
                spellCheck={false}
                value={secretDraft}
                onChange={(e) => setSecretDraft(e.target.value)}
              />
              <span className="text-xs text-muted-foreground">AES-256-GCM 落库前仅单次内存读取</span>
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sc-invalid-input">校验失败报错态样本</Label>
              <Input
                id="sc-invalid-input"
                defaultValue="http://127.0.0.1:11434/v1"
                aria-invalid="true"
                aria-describedby="sc-invalid-msg"
              />
              <span id="sc-invalid-msg" className="text-xs text-err">
                SSRF_BLOCKED：默认禁止将回环或内网网段设为上游地址
              </span>
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sc-search-input">日志检索（保尾随空格 + 中文 IME 锁）</Label>
              <SearchInput
                id="sc-search-input"
                value={searchQuery}
                onSearchChange={setSearchQuery}
                placeholder="搜索模型、掩码或 Request ID…"
              />
              <span className="text-xs text-muted-foreground">
                当前保留原词：<code className="font-mono">&quot;{searchQuery}&quot;</code>
              </span>
            </div>
          </div>

          <div className="grid gap-4 md:grid-cols-2">
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sc-textarea">调用策略备注（Textarea）</Label>
              <Textarea
                id="sc-textarea"
                value={noteText}
                onChange={(e) => setNoteText(e.target.value)}
              />
            </div>

            <div className="flex flex-col justify-between gap-3 rounded-lg bg-sunken p-4">
              <div className="flex items-center justify-between gap-3">
                <div className="min-w-0">
                  <Label htmlFor="sc-sw-stream" className="text-foreground">
                    强制注入 stream_options.include_usage
                  </Label>
                  <p className="text-xs text-muted-foreground">打开态使用墨色反色轨道，不抢主按钮橙色</p>
                </div>
                <Switch id="sc-sw-stream" checked={streamEnabled} onCheckedChange={setStreamEnabled} />
              </div>

              <div className="flex items-center justify-between gap-3">
                <div className="min-w-0">
                  <Label htmlFor="sc-sw-failover" className="text-foreground">
                    首包前 429/5xx 跨号池自动故障切换 (SM)
                  </Label>
                  <p className="text-xs text-muted-foreground">TTFT 刷出后严禁静默拼接流</p>
                </div>
                <Switch
                  id="sc-sw-failover"
                  size="sm"
                  checked={autoFailover}
                  onCheckedChange={setAutoFailover}
                />
              </div>

              <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
                <span className="text-xs text-muted-foreground">分段筛选器（带等宽计数）：</span>
                <ToggleGroup
                  type="single"
                  size="sm"
                  value={statusSegment}
                  onValueChange={(v) => {
                    if (v) setStatusSegment(v);
                  }}
                  aria-label="请求状态筛选"
                >
                  <ToggleGroupItem value="all" count={18}>
                    全部
                  </ToggleGroupItem>
                  <ToggleGroupItem value="ok" count={16}>
                    成功
                  </ToggleGroupItem>
                  <ToggleGroupItem value="error" count={2}>
                    异常
                  </ToggleGroupItem>
                </ToggleGroup>
              </div>
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-3 border-t pt-3 text-xs text-muted-foreground">
            <span>后台轮询刷新期间不会覆盖正在编辑的草稿值（L2 脏表单保护契约）。</span>
            <div className="flex items-center gap-2">
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  setKeyName("主力研发网关 Key");
                  setRpmLimit(240);
                  toast.info("已还原表单草稿");
                }}
              >
                还原修改
              </Button>
              <Button
                variant="outline"
                size="sm"
                onClick={() => toast.success("已保存子 Key 配置（版本 v2）")}
              >
                保存配置
              </Button>
            </div>
          </div>
        </Panel>
      </section>
    </>
  );
}
