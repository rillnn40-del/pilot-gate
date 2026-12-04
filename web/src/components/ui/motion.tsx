import { animate, motion, MotionConfig, useReducedMotion, type Variants } from "motion/react";
import { type ReactNode, useLayoutEffect, useRef, useState } from "react";

import { cn } from "@/lib/utils";

export const EASE: [number, number, number, number] = [0.2, 0.8, 0.2, 1];

export function MotionRoot({ children }: { children: ReactNode }) {
  return <MotionConfig reducedMotion="user">{children}</MotionConfig>;
}

const revealItemVariants: Variants = {
  hidden: { opacity: 0, y: 8 },
  show: (index: number = 0) => ({
    opacity: 1,
    y: 0,
    transition: {
      duration: 0.32,
      delay: Math.min(Math.max(0, index), 8) * 0.05,
      ease: EASE,
    },
  }),
};

export function Stagger({ className, children }: { className?: string; children: ReactNode }) {
  const reducedMotion = useReducedMotion();
  return (
    <motion.div className={className} initial={reducedMotion ? false : "hidden"} animate="show">
      {children}
    </motion.div>
  );
}

export function Reveal({
  index = 0,
  className,
  children,
}: {
  index?: number;
  className?: string;
  children: ReactNode;
}) {
  return (
    <motion.div custom={index} variants={revealItemVariants} className={cn("min-w-0", className)}>
      {children}
    </motion.div>
  );
}

export interface AnimatedNumberProps {
  value: number | null | undefined;
  format?: (value: number) => string;
  duration?: number;
  resetKey?: string | number;
  className?: string;
}

const defaultNumberFormat = (v: number): string => String(Math.round(v));
const isValidFinite = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);

/**
 * L4 配方 2 可打断数字滚动：
 * - 首值直显不从 0 滚；
 * - 非有限数/null/undefined 安全回退 "—"，绝不产出 NaN；
 * - 遵守 prefers-reduced-motion 与实体切换 resetKey。
 */
export function AnimatedNumber({
  value,
  format = defaultNumberFormat,
  duration = 0.4,
  resetKey,
  className,
}: AnimatedNumberProps) {
  const [initialText] = useState(() => (isValidFinite(value) ? format(value) : "—"));
  const nodeRef = useRef<HTMLSpanElement>(null);
  const shownRef = useRef<number | null>(isValidFinite(value) ? value : null);
  const formatRef = useRef(format);
  const resetRef = useRef(resetKey);
  const reducedMotion = useReducedMotion();

  useLayoutEffect(() => {
    formatRef.current = format;
    if (nodeRef.current && shownRef.current !== null && Number.isFinite(shownRef.current)) {
      nodeRef.current.textContent = format(shownRef.current);
    }
  });

  useLayoutEffect(() => {
    const node = nodeRef.current;
    if (!node) return;
    const resetChanged = resetRef.current !== resetKey;
    resetRef.current = resetKey;

    if (!isValidFinite(value)) {
      shownRef.current = null;
      node.textContent = "—";
      return;
    }

    const show = (next: number) => {
      shownRef.current = next;
      node.textContent = formatRef.current(next);
    };

    const from = shownRef.current;
    if (
      resetChanged ||
      from === null ||
      reducedMotion ||
      duration <= 0 ||
      from === value ||
      formatRef.current(from) === formatRef.current(value)
    ) {
      show(value);
      return;
    }

    const controls = animate(from, value, { duration, ease: EASE, onUpdate: show });
    return () => controls.stop();
  }, [value, duration, reducedMotion, resetKey]);

  return (
    <span ref={nodeRef} className={cn("tabular-nums", className)}>
      {initialText}
    </span>
  );
}
