import type { ReactNode } from "react";

import { cn } from "@/lib/utils";

export interface PanelProps {
  title?: ReactNode;
  eyebrow?: string;
  description?: ReactNode;
  action?: ReactNode;
  errorHighlight?: boolean;
  className?: string;
  bodyClassName?: string;
  children: ReactNode;
}

/**
 * 落日暖纸无边框层级卡片（surface 发丝环，内部次级分组改用 bg-sunken 凹面区块）。
 */
export function Panel({
  title,
  eyebrow,
  description,
  action,
  errorHighlight = false,
  className,
  bodyClassName,
  children,
}: PanelProps) {
  const hasHeader = Boolean(title || eyebrow || description || action);

  return (
    <section
      className={cn(
        "surface flex h-full flex-col gap-5 p-5 sm:p-6",
        errorHighlight && "shadow-[inset_0_0_0_1.5px_var(--err)]",
        className,
      )}
    >
      {hasHeader && (
        <header className="flex items-start justify-between gap-3">
          <div className="flex min-w-0 flex-col gap-1">
            {eyebrow && <span className="eyebrow">{eyebrow}</span>}
            {title && <h2 className="text-base font-semibold text-foreground">{title}</h2>}
            {description && <p className="text-sm text-muted-foreground">{description}</p>}
          </div>
          {action && <div className="flex shrink-0 items-center gap-2">{action}</div>}
        </header>
      )}
      <div className={cn("flex min-w-0 flex-1 flex-col", bodyClassName)}>{children}</div>
    </section>
  );
}
