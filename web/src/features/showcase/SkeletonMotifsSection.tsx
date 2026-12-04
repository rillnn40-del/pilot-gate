import { DatabaseIcon } from "lucide-react";
import { useState } from "react";
import { ErrorBoundary } from "react-error-boundary";

import { Logo, LogoTile } from "@/components/motifs/Logo";
import { PixelBars, type PixelBarPoint } from "@/components/motifs/PixelBars";
import { PixelSunset } from "@/components/motifs/PixelSunset";
import { SegmentBar } from "@/components/motifs/SegmentBar";
import { SunsetPixelMeter } from "@/components/motifs/SunsetPixelMeter";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Panel } from "@/components/ui/panel";
import { PageSkeleton, Skeleton } from "@/components/ui/skeleton";
import { formatPercent } from "@/shared/format";

import { SectionHeading } from "./showcaseShared";

const SAMPLE_BAR_POINTS: readonly PixelBarPoint[] = [
  { label: "12-01", value: 18, tone: "ok" },
  { label: "12-02", value: 32, tone: "ok" },
  { label: "12-03", value: 26, tone: "ok" },
  { label: "12-04", value: 49, tone: "ok" },
  { label: "12-05", value: 64, tone: "ok" },
  { label: "12-06", value: 41, tone: "ok" },
  { label: "12-07", value: 55, tone: "err" },
  { label: "12-08", value: 72, tone: "ok" },
  { label: "12-09", value: 88, tone: "ok" },
  { label: "12-10", value: 38, tone: "muted" },
  { label: "12-11", value: 76, tone: "ok" },
  { label: "12-12", value: 94, tone: "ok" },
  { label: "12-13", value: 83, tone: "ok" },
  { label: "12-14", value: 108, tone: "ok" },
];

export function SkeletonMotifsSection() {
  const [shimmerActive, setShimmerActive] = useState(true);
  const [barsEmptyMode, setBarsEmptyMode] = useState(false);

  return (
    <>
      {/* ==================== 07 骨架屏 ==================== */}
      <section id="sec-07" className="flex scroll-mt-20 flex-col gap-4">
        <SectionHeading
          code="07"
          eyebrow="SKELETONS & LOADING GUARD"
          title="同形骨架屏"
          description="全部骨架统一携带 data-skeleton='' 标记，仅在首次尚无数据 (!data) 时出现；关闭流光或开启减少动态效果后保持柔和静默占位。"
        />

        <Panel
          eyebrow="SHIMMER & STATIC"
          title="单行、指标块与 Bento 同形骨架预览"
          action={
            <Button variant="outline" size="sm" onClick={() => setShimmerActive((s) => !s)}>
              {shimmerActive ? "切换静默占位预览" : "开启流光扫掠"}
            </Button>
          }
          bodyClassName="gap-5"
        >
          <div className="grid gap-4 md:grid-cols-3">
            <div className="flex flex-col gap-2.5 rounded-lg bg-sunken p-4">
              <span className="eyebrow">TEXT LINES</span>
              <Skeleton shimmer={shimmerActive} className="h-4 w-28" />
              <Skeleton shimmer={shimmerActive} className="h-8 w-44" />
              <Skeleton shimmer={shimmerActive} className="h-3.5 w-full" />
            </div>

            <div className="flex flex-col gap-2.5 rounded-lg bg-sunken p-4">
              <span className="eyebrow">METER & STATS</span>
              <Skeleton shimmer={shimmerActive} className="h-5 w-36" />
              <Skeleton shimmer={shimmerActive} className="h-4 w-full rounded-xs" />
              <div className="mt-auto grid grid-cols-3 gap-2 pt-2">
                <Skeleton shimmer={shimmerActive} className="h-10 w-full" />
                <Skeleton shimmer={shimmerActive} className="h-10 w-full" />
                <Skeleton shimmer={shimmerActive} className="h-10 w-full" />
              </div>
            </div>

            <div className="flex flex-col justify-between gap-2.5 rounded-lg bg-sunken p-4">
              <span className="eyebrow">TABLE ROWS</span>
              <Skeleton shimmer={shimmerActive} className="h-7 w-full" />
              <Skeleton shimmer={shimmerActive} className="h-7 w-full" />
              <Skeleton shimmer={shimmerActive} className="h-7 w-4/5" />
            </div>
          </div>

          <div className="border-t pt-4">
            <p className="mb-3 text-xs text-muted-foreground">Bento 整页同形骨架缩略样本（PageSkeleton）：</p>
            <PageSkeleton />
          </div>
        </Panel>
      </section>

      {/* ==================== 08 品牌母题与数据件 ==================== */}
      <section id="sec-08" className="flex scroll-mt-20 flex-col gap-4">
        <SectionHeading
          code="08"
          eyebrow="MOTIFS & DATA VISUALIZATION"
          title="品牌母题与纯 SVG 像素数据件"
          description="整数网格 crispEdges 像素母题：额度条跨阈值整条换色且未知态统一显 '—' 安全占位，全页仅保留唯一一处 PixelSunset 主视觉。"
        />

        <ErrorBoundary
          fallbackRender={({ error, resetErrorBoundary }) => (
            <Panel eyebrow="ERROR BOUNDARY" title="数据可视化区块已局部降级" errorHighlight>
              <p className="text-sm text-err">{error instanceof Error ? error.message : "渲染异常"}</p>
              <div className="mt-3">
                <Button variant="outline" size="sm" onClick={resetErrorBoundary}>
                  重试渲染
                </Button>
              </div>
            </Panel>
          )}
        >
          <div className="grid gap-4 lg:grid-cols-3">
            {/* SunsetPixelMeter 五态 + 次要墨色条 */}
            <Panel
              eyebrow="SUNSET PIXEL METER"
              title="像素额度条五态矩阵（正常 / 警告 / 告急 / 耗尽 / 未知）"
              description="越过剩余阈值时整条让位给状态色，旁配 tabular-nums 精确读数。"
              className="lg:col-span-2"
              bodyClassName="gap-3.5"
            >
              {[
                {
                  id: "ok",
                  name: "正常充裕（落日五色渐变）",
                  percent: 78 as number | null,
                  display: "78% · $39.00",
                  badge: <Badge variant="ok" dot>正常</Badge>,
                },
                {
                  id: "warn",
                  name: "余额预警（<= 30% 整条切换琥珀色）",
                  percent: 25 as number | null,
                  display: "25% · $12.50",
                  badge: <Badge variant="warn" dot>警告</Badge>,
                },
                {
                  id: "low",
                  name: "额度告急（<= 10% 整条切换冷绯红）",
                  percent: 8 as number | null,
                  display: "8% · $4.00",
                  badge: <Badge variant="err" dot>告急</Badge>,
                },
                {
                  id: "zero",
                  name: "配额耗尽（0% 一格不亮）",
                  percent: 0 as number | null,
                  display: "0% · $0.00",
                  badge: <Badge variant="err">已耗尽</Badge>,
                },
                {
                  id: "unknown",
                  name: "未知 / 无限额（空值一格不亮，统一显 — 安全占位）",
                  percent: null as number | null,
                  display: formatPercent(null),
                  badge: <Badge variant="neutral">无限额</Badge>,
                },
              ].map((row) => (
                <div key={row.id} className="flex flex-col gap-2 rounded-lg bg-sunken p-3.5">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2">
                      {row.badge}
                      <span className="text-sm font-medium text-foreground">{row.name}</span>
                    </div>
                    <span className="font-mono text-sm font-medium tabular-nums text-foreground">
                      {row.display}
                    </span>
                  </div>
                  <SunsetPixelMeter percent={row.percent} label={row.name} cells={28} />
                </div>
              ))}

              <div className="flex flex-col gap-2 rounded-lg bg-sunken p-3.5">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-sm font-medium text-ink-2">
                    次要指标对照（tone=&quot;ink&quot; 墨色刻度，避免同卡双渐变冲突）
                  </span>
                  <span className="font-mono text-sm tabular-nums text-ink-2">62% RPM 利用率</span>
                </div>
                <SunsetPixelMeter
                  percent={62}
                  tone="ink"
                  warnAt={null}
                  lowAt={null}
                  cells={28}
                  label="RPM 利用率"
                />
              </div>
            </Panel>

            {/* Logo 全尺寸 + 全页唯一一处 PixelSunset */}
            <div className="flex flex-col gap-4">
              <Panel
                eyebrow="BRAND MARK"
                title="24×24 整数网格像素标志全尺寸"
                bodyClassName="gap-4"
              >
                <div className="flex flex-wrap items-end gap-4 rounded-lg bg-sunken p-4">
                  <div className="flex flex-col items-center gap-1.5">
                    <Logo size={16} />
                    <span className="font-mono text-xs text-muted-foreground">16px</span>
                  </div>
                  <div className="flex flex-col items-center gap-1.5">
                    <Logo size={24} />
                    <span className="font-mono text-xs text-muted-foreground">24px</span>
                  </div>
                  <div className="flex flex-col items-center gap-1.5">
                    <LogoTile size={32} />
                    <span className="font-mono text-xs text-muted-foreground">Tile 32</span>
                  </div>
                  <div className="flex flex-col items-center gap-1.5">
                    <LogoTile size={44} />
                    <span className="font-mono text-xs text-muted-foreground">Tile 44</span>
                  </div>
                </div>

                {/* 始终深色的落日展示舞台（全页唯一一处 PixelSunset） */}
                <div
                  className="relative flex flex-col items-center justify-center gap-3 overflow-hidden rounded-xl p-6 text-center"
                  style={{ background: "#0f0d0b", color: "#f5f1ea" }}
                >
                  <span className="font-pixel text-pixel tracking-[1px]" style={{ color: "#a39b90" }}>
                    PIXEL SUNSET · RADIUS 9 / CELL 8 / GAP 2
                  </span>
                  <PixelSunset radius={9} cell={8} gap={2} />
                  <p className="text-xs" style={{ color: "#a39b90" }}>
                    扩展 P2 确定性错峰浮现，棋盘格色带过渡
                  </p>
                </div>
              </Panel>
            </div>

            {/* PixelBars 纯 SVG 柱状图 + 空态切换 */}
            <Panel
              eyebrow="PIXEL BARS (SVG)"
              title="最近 14 日请求量整数像素柱状图"
              description="底部红、顶部黄，异常日整根切换为冷绯红 (--err-dot)；支持零数据凹面空态。"
              className="lg:col-span-2"
              action={
                <Button variant="outline" size="xs" onClick={() => setBarsEmptyMode((v) => !v)}>
                  <DatabaseIcon />
                  <span>{barsEmptyMode ? "恢复样本数据" : "预览无数据空态"}</span>
                </Button>
              }
              bodyClassName="justify-between gap-4"
            >
              <PixelBars
                points={barsEmptyMode ? [] : SAMPLE_BAR_POINTS}
                label="最近 14 日 API 请求分布"
                height={130}
                barWidth={12}
                barGap={6}
                showEdgeLabels
              />
              <div className="flex flex-wrap items-center gap-4 text-xs text-muted-foreground">
                <span className="inline-flex items-center gap-1.5">
                  <span aria-hidden="true" className="size-2 bg-sun" /> 正常流量
                </span>
                <span className="inline-flex items-center gap-1.5">
                  <span aria-hidden="true" className="size-2 bg-err-dot" /> 含 429/5xx 异常桶
                </span>
                <span className="inline-flex items-center gap-1.5">
                  <span aria-hidden="true" className="size-2 bg-faint" /> 已取消/降级桶
                </span>
              </div>
            </Panel>

            {/* SegmentBar 比例构成条 */}
            <Panel
              eyebrow="SEGMENT BAR"
              title="模型调用构成条（含零值图例保留）"
              description="值为 0 的维度不画入轨道，但保留在图例中并降至 60% 不透明度。"
              bodyClassName="justify-center gap-4"
            >
              <SegmentBar
                label="模型 Token 消耗占比"
                segments={[
                  { id: "m1", label: "gpt-6.2-sol", value: 640, formattedValue: "640K", tone: "sun-1" },
                  { id: "m2", label: "gpt-6.2-astra", value: 280, formattedValue: "280K", tone: "sun-3" },
                  { id: "m3", label: "claude-opus-5-5", value: 120, formattedValue: "120K", tone: "sun-5" },
                  { id: "m4", label: "deepseek-v4-pro", value: 0, formattedValue: "0", tone: "muted" },
                ]}
              />
            </Panel>
          </div>
        </ErrorBoundary>
      </section>
    </>
  );
}
