import { ToggleGroup as ToggleGroupPrimitive } from "radix-ui";
import * as React from "react";

import { cn } from "@/lib/utils";

const ToggleGroupSizeContext = React.createContext<"default" | "sm">("default");

export type ToggleGroupProps = React.ComponentProps<typeof ToggleGroupPrimitive.Root> & {
  size?: "default" | "sm";
};

function ToggleGroup({
  className,
  size = "default",
  children,
  ...props
}: ToggleGroupProps) {
  return (
    <ToggleGroupSizeContext.Provider value={size}>
      <ToggleGroupPrimitive.Root
        data-slot="toggle-group"
        data-size={size}
        className={cn("inline-flex w-fit items-center gap-0.5 rounded-md bg-secondary p-0.5", className)}
        {...props}
      >
        {children}
      </ToggleGroupPrimitive.Root>
    </ToggleGroupSizeContext.Provider>
  );
}

export interface ToggleGroupItemProps extends React.ComponentProps<typeof ToggleGroupPrimitive.Item> {
  size?: "default" | "sm";
  count?: number;
}

function ToggleGroupItem({
  className,
  size,
  count,
  children,
  ...props
}: ToggleGroupItemProps) {
  const ctxSize = React.useContext(ToggleGroupSizeContext);
  const resolvedSize = size ?? ctxSize;

  return (
    <ToggleGroupPrimitive.Item
      data-slot="toggle-group-item"
      data-size={resolvedSize}
      className={cn(
        "group/tg-item inline-flex min-w-0 shrink-0 items-center justify-center gap-1.5 rounded-[6px] px-2.5 text-sm font-medium whitespace-nowrap text-muted-foreground transition-colors duration-150 outline-none hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-50 data-[size=default]:h-8 data-[size=sm]:h-7 data-[state=on]:bg-card data-[state=on]:text-foreground data-[state=on]:shadow-card dark:data-[state=on]:bg-line-strong [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-3.5",
        className,
      )}
      {...props}
    >
      {children}
      {typeof count === "number" && Number.isFinite(count) && (
        <span className="font-mono text-xs tabular-nums text-muted-foreground group-data-[state=on]/tg-item:text-ink-2">
          {count}
        </span>
      )}
    </ToggleGroupPrimitive.Item>
  );
}

export { ToggleGroup, ToggleGroupItem };
