import { cn } from "@/lib/utils";

const TONES = [
  "bg-sun-1/25 text-avatar-1 dark:bg-sun-1/15",
  "bg-sun-2/25 text-avatar-2 dark:bg-sun-2/15",
  "bg-sun-3/20 text-avatar-3 dark:bg-sun-3/15",
  "bg-sun-4/15 text-avatar-4 dark:bg-sun-4/15",
  "bg-sun-5/12 text-avatar-5 dark:bg-sun-5/20",
] as const;

export function toneIndex(seed: string, paletteSize = TONES.length): number {
  let h = 0;
  for (const ch of seed) {
    h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  }
  return h % Math.max(1, paletteSize);
}

function initialOf(name: string): string {
  const trimmed = (name || "?").trim();
  return (trimmed[0] ?? "?").toUpperCase();
}

export interface ToneAvatarProps {
  name: string;
  seed?: string;
  size?: number;
  className?: string;
}

/**
 * 5 色确定性令牌头像（--color-avatar-1..5），圆角方形 rounded-md，双主题对比度全部 >= 4.5:1。
 */
export function ToneAvatar({ name, seed, size = 32, className }: ToneAvatarProps) {
  const toneClass = TONES[toneIndex(seed ?? name)] ?? TONES[0];

  return (
    <span
      aria-hidden="true"
      className={cn(
        "inline-flex shrink-0 items-center justify-center rounded-md text-sm font-semibold",
        toneClass,
        className,
      )}
      style={{ width: size, height: size }}
    >
      {initialOf(name)}
    </span>
  );
}

export { ToneAvatar as Avatar };
