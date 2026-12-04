import { cva, type VariantProps } from "class-variance-authority";
import * as React from "react";

import { cn } from "@/lib/utils";

const badgeVariants = cva(
  "inline-flex h-5 w-fit shrink-0 items-center justify-center gap-1 overflow-hidden rounded-sm px-1.5 text-xs font-medium whitespace-nowrap [&>svg]:pointer-events-none [&>svg]:size-3",
  {
    variants: {
      variant: {
        neutral: "bg-secondary text-ink-2",
        solid: "bg-primary text-primary-foreground",
        default: "bg-primary text-primary-foreground",
        outline: "text-ink-2 shadow-[inset_0_0_0_1px_var(--line-strong)]",
        ok: "bg-ok-soft text-ok",
        warn: "bg-warn-soft text-warn",
        err: "bg-err-soft text-err",
        sun: "bg-cta text-on-sun",
      },
    },
    defaultVariants: {
      variant: "neutral",
    },
  },
);

type BadgeVariantKey = NonNullable<VariantProps<typeof badgeVariants>["variant"]>;

const dotColors: Record<BadgeVariantKey, string> = {
  neutral: "bg-faint",
  solid: "bg-primary-foreground",
  default: "bg-primary-foreground",
  outline: "bg-faint",
  ok: "bg-ok-dot",
  warn: "bg-warn-dot",
  err: "bg-err-dot",
  sun: "bg-on-sun",
};

export interface BadgeProps
  extends React.ComponentProps<"span">,
    VariantProps<typeof badgeVariants> {
  /** 是否在文字前渲染 6px 直角状态方点（禁加 rounded-full）。 */
  dot?: boolean;
  /** 是否启用 11px Departure Mono 像素等宽字（用于 HTTP 状态码或版本号短码）。 */
  pixel?: boolean;
}

function Badge({
  className,
  variant = "neutral",
  dot = false,
  pixel = false,
  children,
  ...props
}: BadgeProps) {
  const resolvedVariant: BadgeVariantKey = variant ?? "neutral";

  return (
    <span
      data-slot="badge"
      className={cn(
        badgeVariants({ variant: resolvedVariant }),
        pixel && "font-pixel text-pixel font-normal tracking-[1px]",
        className,
      )}
      {...props}
    >
      {dot && <span aria-hidden="true" className={cn("size-1.5 shrink-0", dotColors[resolvedVariant])} />}
      {children}
    </span>
  );
}

export { Badge, badgeVariants };
