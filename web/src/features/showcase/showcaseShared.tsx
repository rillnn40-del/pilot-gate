export interface ShowcaseSectionMeta {
  readonly id: string;
  readonly code: string;
  readonly label: string;
}

export const SHOWCASE_SECTIONS: readonly ShowcaseSectionMeta[] = [
  { id: "sec-01", code: "01", label: "色板与状态" },
  { id: "sec-02", code: "02", label: "字阶与字重" },
  { id: "sec-03", code: "03", label: "按钮全矩阵" },
  { id: "sec-04", code: "04", label: "徽标与标签" },
  { id: "sec-05", code: "05", label: "表单控件" },
  { id: "sec-06", code: "06", label: "浮层触发器" },
  { id: "sec-07", code: "07", label: "骨架屏" },
  { id: "sec-08", code: "08", label: "母题与数据件" },
] as const;

export function scrollToShowcaseSection(id: string): void {
  const el = document.getElementById(id);
  if (!el) return;
  const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
  el.scrollIntoView({ behavior: reduced ? "auto" : "smooth", block: "start" });
}

export function SectionHeading({
  code,
  eyebrow,
  title,
  description,
}: {
  code: string;
  eyebrow: string;
  title: string;
  description: string;
}) {
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center gap-2">
        <span className="inline-flex h-5 items-center justify-center rounded-xs bg-secondary px-1.5 font-pixel text-pixel tracking-[1px] text-ink-2">
          {code}
        </span>
        <span className="eyebrow">{eyebrow}</span>
      </div>
      <h2 className="text-xl font-semibold text-foreground">{title}</h2>
      <p className="text-sm text-muted-foreground">{description}</p>
    </div>
  );
}
