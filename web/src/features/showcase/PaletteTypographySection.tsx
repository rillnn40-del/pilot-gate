import {
  AlertTriangleIcon,
  CheckIcon,
  CopyIcon,
  PlusIcon,
  ShieldAlertIcon,
} from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import { AnimatedNumber, Reveal, Stagger } from "@/components/ui/motion";
import { Panel } from "@/components/ui/panel";
import {
  copyText,
  formatInteger,
  formatLatencyMs,
  formatNanoUsd,
  formatPercent,
  formatRelativeAge,
} from "@/shared/format";

import { SectionHeading } from "./showcaseShared";

interface CodeToken {
  kind: "plain" | "kw" | "flag" | "key" | "str";
  text: string;
}

const CURL_TOKENS: readonly CodeToken[] = [
  { kind: "kw", text: "curl" },
  { kind: "plain", text: " " },
  { kind: "flag", text: "-X POST" },
  { kind: "plain", text: " http://127.0.0.1:3000/v1/chat/completions \\\n  " },
  { kind: "flag", text: "-H" },
  { kind: "plain", text: " " },
  { kind: "str", text: '"Authorization: Bearer sk-pilot-7f...9c1d"' },
  { kind: "plain", text: " \\\n  " },
  { kind: "flag", text: "-d" },
  { kind: "plain", text: " '{" },
  { kind: "key", text: '"model"' },
  { kind: "plain", text: ": " },
  { kind: "str", text: '"gpt-6.2-sol"' },
  { kind: "plain", text: ", " },
  { kind: "key", text: '"stream"' },
  { kind: "plain", text: ": " },
  { kind: "kw", text: "true" },
  { kind: "plain", text: "}'" },
];

const CODE_TOKEN_CLASS: Record<CodeToken["kind"], string> = {
  plain: "text-code-ink",
  kw: "text-code-kw",
  flag: "text-code-flag",
  key: "text-code-key",
  str: "text-code-str",
};

export function PaletteTypographySection() {
  const [copiedCurl, setCopiedCurl] = useState(false);
  const [sampleNowMs] = useState(() => Date.now());
  const [heroBalanceNano, setHeroBalanceNano] = useState(42_800_000_000);

  const handleCopyCurl = async () => {
    const raw = CURL_TOKENS.map((t) => t.text).join("");
    const ok = await copyText(raw);
    if (ok) {
      setCopiedCurl(true);
      toast.success("已复制 cURL 示例命令");
      window.setTimeout(() => setCopiedCurl(false), 1600);
    } else {
      toast.error("剪贴板不可用，请手动选中复制");
    }
  };

  return (
    <>
      {/* ==================== 01 色板与状态 ==================== */}
      <section id="sec-01" className="flex scroll-mt-20 flex-col gap-4">
        <SectionHeading
          code="01"
          eyebrow="SURFACES & SEMANTICS"
          title="色板与状态"
          description="四层无边框底面靠明度与发丝环区分，品牌落日色与冷绯红错误色严格隔离，双主题 74 组对比度全部通过 WCAG AA。"
        />

        <Stagger className="grid gap-4 lg:grid-cols-3">
          <Reveal index={0} className="lg:col-span-2">
            <Panel
              eyebrow="SURFACE HIERARCHY"
              title="四层底面与墨色阶梯"
              description="遵循 底面 → 面板 → 凹面 单向嵌套，严禁框中框。"
            >
              <div className="grid gap-3 sm:grid-cols-2">
                <div className="rounded-lg bg-background p-4 shadow-card">
                  <span className="eyebrow">BACKGROUND</span>
                  <p className="mt-1 text-base font-semibold text-foreground">页面底面 (--background)</p>
                  <p className="mt-1 text-sm text-ink-2">次墨正文 (--ink-2)：表单标签与常规说明</p>
                  <p className="mt-0.5 text-xs text-muted-foreground">
                    弱化文字 (--muted-foreground)：眉标与表头
                  </p>
                </div>

                <div className="rounded-lg bg-sunken p-4">
                  <span className="eyebrow">SUNKEN</span>
                  <p className="mt-1 text-base font-semibold text-foreground">凹面区块 (--sunken)</p>
                  <p className="mt-1 text-sm text-ink-2">用于卡片内次级键值统计、分段槽与空状态</p>
                  <p className="mt-0.5 text-xs text-muted-foreground">
                    凹面禁放 --faint 与 --brand 链接，保证 4.70:1+ 对比度
                  </p>
                </div>

                <div className="rounded-lg bg-popover p-4 shadow-pop">
                  <span className="eyebrow">POPOVER</span>
                  <p className="mt-1 text-base font-semibold text-popover-foreground">
                    浮层底面 (--popover)
                  </p>
                  <p className="mt-1 text-xs text-muted-foreground">
                    专供下拉菜单、气泡、命令面板与 Toast 悬浮承载
                  </p>
                </div>

                <div className="flex flex-col justify-between rounded-lg bg-card p-4 shadow-card">
                  <div>
                    <span className="eyebrow">SUNSET RAMP</span>
                    <p className="mt-1 text-sm font-medium text-brand">品牌文字链接色 (--brand)</p>
                  </div>
                  <div className="mt-3 flex flex-col gap-2">
                    <div role="img" className="grid grid-cols-5 gap-1" aria-label="落日五色阶梯">
                      <span className="h-5 bg-sun-1" />
                      <span className="h-5 bg-sun-2" />
                      <span className="h-5 bg-sun-3" />
                      <span className="h-5 bg-sun-4" />
                      <span className="h-5 bg-sun-5" />
                    </div>
                    <div className="flex h-7 items-center justify-between rounded-sm bg-cta px-2.5 text-xs font-medium text-on-sun">
                      <span>CTA 渐变 (--gradient-cta)</span>
                      <span className="font-mono">on-sun #1A1714</span>
                    </div>
                  </div>
                </div>
              </div>
            </Panel>
          </Reveal>

          <Reveal index={1}>
            <Panel
              eyebrow="STATUS ISOLATION"
              title="三态语义横幅与深色代码块"
              description="状态一律采用图标 + 文字 + 状态色三联表达。"
              bodyClassName="gap-3"
            >
              <div role="status" className="flex items-start gap-2.5 rounded-lg bg-ok-soft px-3.5 py-2.5">
                <CheckIcon className="mt-0.5 size-4 shrink-0 text-ok" aria-hidden="true" />
                <div className="min-w-0 text-xs">
                  <p className="font-medium text-ok">主干渠道运行正常</p>
                  <p className="mt-0.5 text-ink-2">2 个号池全部在线，最近 15 分钟零故障切换。</p>
                </div>
              </div>

              <div role="status" className="flex items-start gap-2.5 rounded-lg bg-warn-soft px-3.5 py-2.5">
                <AlertTriangleIcon className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden="true" />
                <div className="min-w-0 text-xs">
                  <p className="font-medium text-warn">备选密钥进入冷却</p>
                  <p className="mt-0.5 text-ink-2">Tier-5 备号 #2 触发 429，将于 45 秒后自动探测恢复。</p>
                </div>
              </div>

              <div role="alert" className="flex items-start gap-2.5 rounded-lg bg-err-soft px-3.5 py-2.5">
                <ShieldAlertIcon className="mt-0.5 size-4 shrink-0 text-err" aria-hidden="true" />
                <div className="min-w-0 text-xs">
                  <p className="font-medium text-err">拦截内网 SSRF 地址</p>
                  <p className="mt-0.5 text-ink-2">已阻断指向 169.254.169.254 的上游探测请求。</p>
                </div>
              </div>

              <div className="mt-auto rounded-lg bg-code p-3.5 text-code-ink">
                <div className="mb-2 flex items-center justify-between border-b border-code-line pb-2">
                  <span className="font-pixel text-pixel tracking-[1px] text-code-str">CURL · DATA PLANE</span>
                  <button
                    type="button"
                    onClick={() => void handleCopyCurl()}
                    aria-label="复制 cURL 代码片段"
                    className="inline-flex items-center gap-1 rounded-sm px-2 py-0.5 text-xs text-code-ink transition-colors hover:bg-white/10 focus-visible:outline-2 focus-visible:outline-ring"
                  >
                    {copiedCurl ? (
                      <CheckIcon className="size-3.5 text-code-kw" />
                    ) : (
                      <CopyIcon className="size-3.5" />
                    )}
                    <span>{copiedCurl ? "已复制" : "复制"}</span>
                  </button>
                </div>
                <pre
                  tabIndex={0}
                  aria-label="cURL 请求示例代码"
                  className="overflow-x-auto rounded-xs font-mono text-xs leading-5 focus-visible:outline-2 focus-visible:outline-ring"
                >
                  <code>
                    {CURL_TOKENS.map((tok, i) => (
                      <span key={i} className={CODE_TOKEN_CLASS[tok.kind]}>
                        {tok.text}
                      </span>
                    ))}
                  </code>
                </pre>
              </div>
            </Panel>
          </Reveal>
        </Stagger>
      </section>

      {/* ==================== 02 字阶与字重 ==================== */}
      <section id="sec-02" className="flex scroll-mt-20 flex-col gap-4">
        <SectionHeading
          code="02"
          eyebrow="TYPOGRAPHY & WEIGHTS"
          title="字阶与字重"
          description="严格锁定 7 档字号 + 2 档整数像素字与 400/500/600 三档字重，交互文字统一 500 防止 Windows 微软雅黑回退成 700 粗体。"
        />

        <div className="grid gap-4 lg:grid-cols-3">
          <Panel
            eyebrow="HERO & SCALE"
            title="7 档字号阶梯与可打断滚动主数字"
            className="lg:col-span-2"
            action={
              <Button
                variant="outline"
                size="sm"
                onClick={() => setHeroBalanceNano((v) => v + 5_250_000_000)}
              >
                <PlusIcon />
                <span>模拟入账 +$5.25</span>
              </Button>
            }
          >
            <div className="flex flex-col gap-4">
              <div className="rounded-lg bg-sunken p-4">
                <span className="eyebrow">TEXT-HERO · 44PX / 48PX · SEMIBOLD 600</span>
                <div className="mt-1 flex items-baseline gap-2">
                  <AnimatedNumber
                    value={heroBalanceNano}
                    format={(v) => formatNanoUsd(v)}
                    className="text-hero font-semibold tracking-tight text-foreground"
                  />
                  <span className="text-lg font-medium text-muted-foreground">USD 可用余额</span>
                </div>
              </div>

              <dl className="grid gap-2.5 text-foreground">
                <div className="flex flex-wrap items-baseline justify-between gap-2 border-b pb-2">
                  <dt className="font-mono text-xs text-muted-foreground">text-2xl (28/34 · 600)</dt>
                  <dd className="text-2xl font-semibold tracking-tight tabular-nums">
                    {formatInteger(325_728)} Tokens
                  </dd>
                </div>
                <div className="flex flex-wrap items-baseline justify-between gap-2 border-b pb-2">
                  <dt className="font-mono text-xs text-muted-foreground">text-xl (20/28 · 600)</dt>
                  <dd className="text-xl font-semibold">多租户虚拟密钥与上游号池总览</dd>
                </div>
                <div className="flex flex-wrap items-baseline justify-between gap-2 border-b pb-2">
                  <dt className="font-mono text-xs text-muted-foreground">text-lg (16/24 · 600)</dt>
                  <dd className="text-lg font-semibold">弹窗标题与窄屏防自动缩放输入框字号</dd>
                </div>
                <div className="flex flex-wrap items-baseline justify-between gap-2 border-b pb-2">
                  <dt className="font-mono text-xs text-muted-foreground">text-base (14/22 · 400/600)</dt>
                  <dd className="text-base">控制台默认正文与卡片标题基准字号（14px 高密度工具感）</dd>
                </div>
                <div className="flex flex-wrap items-baseline justify-between gap-2 border-b pb-2">
                  <dt className="font-mono text-xs text-muted-foreground">text-sm (13/20 · 500)</dt>
                  <dd className="text-sm font-medium text-ink-2">
                    按钮、侧栏导航、表单标签（500 字重在中文 Windows 下清晰不发粗）
                  </dd>
                </div>
                <div className="flex flex-wrap items-baseline justify-between gap-2">
                  <dt className="font-mono text-xs text-muted-foreground">text-xs (12/16 · 400)</dt>
                  <dd className="text-xs text-muted-foreground">
                    表头、图注与次要说明 · 最近同步：{formatRelativeAge(sampleNowMs - 12_000, sampleNowMs)}
                  </dd>
                </div>
              </dl>
            </div>
          </Panel>

          <Panel
            eyebrow="MONO & PIXEL"
            title="等宽对齐与 Departure Mono 点缀"
            description="像素字严格锁定 11px 与 22px 整数像素，仅排拉丁字母与数字。"
            bodyClassName="gap-4"
          >
            <div className="rounded-lg bg-sunken p-3.5">
              <span className="eyebrow">DEPARTURE MONO · 22PX CODE</span>
              <p className="mt-2 font-pixel text-pixel-lg tracking-[4px] text-foreground select-all">
                PILOT-2026
              </p>
              <p className="mt-1 text-xs text-muted-foreground">一次性邀请码 / 兑换码整段选中展示</p>
            </div>

            <dl className="grid grid-cols-2 gap-3 rounded-lg bg-sunken p-3.5 text-xs">
              <div>
                <dt className="text-muted-foreground">子密钥掩码</dt>
                <dd className="mt-1 font-mono text-sm text-foreground">sk-pilot-7f...9c1d</dd>
              </div>
              <div>
                <dt className="text-muted-foreground">首包 / 总耗时</dt>
                <dd className="mt-1 font-mono text-sm tabular-nums text-foreground">
                  {formatLatencyMs(115)} / {formatLatencyMs(12_680)}
                </dd>
              </div>
              <div>
                <dt className="text-muted-foreground">单次微额扣费</dt>
                <dd className="mt-1 font-mono text-sm tabular-nums text-foreground">
                  {formatNanoUsd(45_600, { maximumFractionDigits: 6 })}
                </dd>
              </div>
              <div>
                <dt className="text-muted-foreground">缺失值安全兜底</dt>
                <dd className="mt-1 font-mono text-sm tabular-nums text-foreground">
                  {formatNanoUsd(Number.NaN)} / {formatPercent(null)}
                </dd>
              </div>
            </dl>
          </Panel>
        </div>
      </section>
    </>
  );
}
