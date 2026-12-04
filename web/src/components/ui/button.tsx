import { cva, type VariantProps } from "class-variance-authority";
import { LoaderCircleIcon } from "lucide-react";
import { Slot } from "radix-ui";
import * as React from "react";

import { cn } from "@/lib/utils";

import { Tooltip, TooltipContent, TooltipTrigger } from "./tooltip";

const ctaClasses =
  "bg-cta text-on-sun shadow-[inset_0_1px_0_rgb(255_255_255/0.4),inset_0_-1px_0_rgb(26_23_20/0.12)] hover:brightness-105 active:brightness-95";

const buttonVariants = cva(
  "inline-flex shrink-0 items-center justify-center gap-2 rounded-md text-sm font-medium whitespace-nowrap transition-[background-color,color,box-shadow,filter,transform] duration-150 outline-none select-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring enabled:active:translate-y-px aria-disabled:active:translate-y-0 disabled:pointer-events-none disabled:opacity-50 aria-disabled:opacity-50 aria-disabled:cursor-not-allowed [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4",
  {
    variants: {
      variant: {
        cta: ctaClasses,
        default: ctaClasses,
        primary: "bg-primary text-primary-foreground hover:opacity-90",
        secondary: "bg-secondary text-secondary-foreground hover:bg-line-strong/70",
        outline: "border border-input bg-card text-foreground hover:bg-secondary dark:bg-transparent dark:hover:bg-accent",
        ghost: "text-ink-2 hover:bg-accent hover:text-foreground",
        destructive: "bg-destructive text-white hover:brightness-110 dark:text-on-sun",
        "destructive-soft": "bg-err-soft text-err hover:brightness-95 dark:hover:brightness-125",
        link: "text-brand underline-offset-4 hover:underline",
      },
      size: {
        default: "h-9 px-4 has-[>svg]:px-3",
        xs: "h-6 gap-1 rounded-sm px-2 text-xs has-[>svg]:px-1.5 [&_svg:not([class*='size-'])]:size-3",
        sm: "h-8 gap-1.5 px-3 has-[>svg]:px-2.5",
        lg: "h-11 px-6 text-base has-[>svg]:px-4",
        icon: "size-9",
        "icon-xs": "size-6 rounded-sm [&_svg:not([class*='size-'])]:size-3",
        "icon-sm": "size-8",
        "icon-lg": "size-11",
      },
    },
    defaultVariants: {
      variant: "cta",
      size: "default",
    },
  },
);

export interface ButtonProps
  extends React.ComponentProps<"button">,
    VariantProps<typeof buttonVariants> {
  asChild?: boolean;
  loading?: boolean;
}

function Button({
  className,
  variant = "cta",
  size = "default",
  asChild = false,
  loading = false,
  disabled,
  children,
  ...props
}: ButtonProps) {
  if (asChild) {
    return (
      <Slot.Root
        data-slot="button"
        className={cn(buttonVariants({ variant, size, className }))}
        {...props}
      >
        {children}
      </Slot.Root>
    );
  }

  return (
    <button
      data-slot="button"
      type={props.type ?? "button"}
      disabled={disabled || loading}
      aria-busy={loading || undefined}
      className={cn(buttonVariants({ variant, size, className }))}
      {...props}
    >
      {loading && <LoaderCircleIcon className="size-4 animate-spin" aria-hidden="true" />}
      {children}
    </button>
  );
}

export interface IconActionProps {
  label: string;
  reasonWhenDisabled?: string;
  onClick?: React.MouseEventHandler<HTMLButtonElement>;
  disabled?: boolean;
  variant?: "ghost" | "outline" | "secondary" | "destructive-soft";
  size?: "icon" | "icon-sm" | "icon-xs";
  className?: string;
  children: React.ReactNode;
}

/**
 * Radix (--base radix) 禁用原因键盘 Tab 可达包装（L2 console-ui-craft 硬契约）：
 * 外层聚焦包裹层在按钮 disabled 时仍保持键盘 Tab 可达并唤醒 Tooltip 说明原因，零原生 title。
 */
function IconAction({
  label,
  reasonWhenDisabled,
  onClick,
  disabled = false,
  variant = "ghost",
  size = "icon-sm",
  className,
  children,
}: IconActionProps) {
  const tip = disabled && reasonWhenDisabled ? `${label}：${reasonWhenDisabled}` : label;

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          tabIndex={disabled ? 0 : undefined}
          className="inline-flex rounded-md outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
        >
          <Button
            variant={variant}
            size={size}
            onClick={onClick}
            disabled={disabled}
            aria-label={tip}
            className={className}
          >
            {children}
          </Button>
        </span>
      </TooltipTrigger>
      <TooltipContent>{tip}</TooltipContent>
    </Tooltip>
  );
}

export { Button, buttonVariants, IconAction };
