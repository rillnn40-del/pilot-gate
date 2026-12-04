import { EyeIcon, EyeOffIcon, SearchIcon, XIcon } from "lucide-react";
import * as React from "react";
import { useDebouncedCallback } from "use-debounce";

import { cn } from "@/lib/utils";

const inputBaseClass =
  "flex h-9 w-full min-w-0 rounded-md border border-input bg-card px-3 py-1 text-lg text-foreground transition-[border-color,box-shadow] duration-150 outline-none placeholder:text-faint focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-3 aria-invalid:ring-destructive/20 md:text-base dark:bg-sunken";

function Input({ className, type = "text", ...props }: React.ComponentProps<"input">) {
  return <input data-slot="input" type={type} className={cn(inputBaseClass, className)} {...props} />;
}

export interface PasswordInputProps extends Omit<React.ComponentProps<"input">, "type"> {
  /** 仅改密表单（无可见用户名框）可传入 hiddenUsername 自动生成密码管理器兼容隐藏域。 */
  hiddenUsername?: string;
}

function PasswordInput({ className, hiddenUsername, ...props }: PasswordInputProps) {
  const [visible, setVisible] = React.useState(false);

  return (
    <div className="relative flex w-full items-center">
      {hiddenUsername !== undefined && (
        <input type="text" name="username" autoComplete="username" value={hiddenUsername} readOnly hidden />
      )}
      <Input
        {...props}
        type={visible ? "text" : "password"}
        className={cn("pr-9 font-mono", className)}
      />
      <button
        type="button"
        onClick={() => setVisible((prev) => !prev)}
        aria-label={visible ? "隐藏密钥内容" : "显示密钥内容"}
        aria-pressed={visible}
        disabled={props.disabled}
        className="absolute right-1.5 inline-flex size-6 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-50"
      >
        {visible ? <EyeOffIcon className="size-3.5" /> : <EyeIcon className="size-3.5" />}
      </button>
    </div>
  );
}

export interface NumericDraftCommitResult {
  ok: boolean;
  value: number;
  raw: string;
}

export interface NumericDraftHandle {
  commitDraft: () => number;
  validateAndCommit: () => NumericDraftCommitResult;
}

export function validateNumericDraftString(
  raw: string,
  opts: { min: number; max: number; integer: boolean; maxDecimals?: number },
): { ok: true; value: number } | { ok: false } {
  const trimmed = raw.trim();
  if (trimmed === "") return { ok: false };
  const pattern = opts.integer ? /^[+-]?\d+$/ : /^[+-]?\d+(?:\.\d+)?$/;
  if (!pattern.test(trimmed)) return { ok: false };
  if (!opts.integer && opts.maxDecimals !== undefined) {
    const dotIdx = trimmed.indexOf(".");
    if (dotIdx >= 0 && trimmed.length - dotIdx - 1 > opts.maxDecimals) {
      return { ok: false };
    }
  }
  const parsed = Number(trimmed);
  if (!Number.isFinite(parsed) || parsed < opts.min || parsed > opts.max) {
    return { ok: false };
  }
  return { ok: true, value: opts.integer ? Math.round(parsed) : parsed };
}

export interface NumericDraftInputProps
  extends Omit<React.ComponentProps<"input">, "value" | "onChange" | "type" | "ref"> {
  value: number;
  min: number;
  max: number;
  integer?: boolean;
  maxDecimals?: number;
  onCommit: (nextValue: number) => void;
  onDraftChange?: (raw: string | null, isDirty: boolean) => void;
  ref?: React.Ref<NumericDraftHandle>;
}

/**
 * L2 半输入数字草稿输入框：
 * 输入期允许空串、负号或半输入小数（全选删空不会立即弹回 min），失焦或回车时校验并钳制到 [min, max]。
 * 支持 validateAndCommit() 严格表单提交拦截与 onDraftChange 即时脏态通知。
 */
function NumericDraftInput({
  value,
  min,
  max,
  integer = true,
  maxDecimals,
  onCommit,
  onDraftChange,
  onBlur,
  onKeyDown,
  className,
  ref,
  ...props
}: NumericDraftInputProps) {
  const [draft, setDraft] = React.useState<string | null>(null);

  const commitDraft = React.useCallback((): number => {
    if (draft === null) return value;
    const trimmed = draft.trim();
    const parsed = trimmed !== "" ? Number(trimmed) : Number.NaN;
    const normalized = Number.isFinite(parsed)
      ? Math.min(max, Math.max(min, integer ? Math.round(parsed) : parsed))
      : value;
    if (normalized !== value) {
      onCommit(normalized);
    }
    setDraft(null);
    onDraftChange?.(null, false);
    return normalized;
  }, [draft, integer, max, min, onCommit, onDraftChange, value]);

  const validateAndCommit = React.useCallback((): NumericDraftCommitResult => {
    if (draft === null) {
      return { ok: true, value, raw: String(value) };
    }
    const check = validateNumericDraftString(draft, { min, max, integer, maxDecimals });
    if (!check.ok) {
      return { ok: false, value, raw: draft };
    }
    if (check.value !== value) {
      onCommit(check.value);
    }
    const rawSubmitted = draft;
    setDraft(null);
    onDraftChange?.(null, false);
    return { ok: true, value: check.value, raw: rawSubmitted };
  }, [draft, integer, max, maxDecimals, min, onCommit, onDraftChange, value]);

  React.useImperativeHandle(ref, () => ({ commitDraft, validateAndCommit }), [
    commitDraft,
    validateAndCommit,
  ]);

  return (
    <Input
      {...props}
      inputMode={integer ? "numeric" : "decimal"}
      value={draft ?? String(value)}
      onChange={(e) => {
        const nextRaw = e.target.value;
        setDraft(nextRaw);
        onDraftChange?.(nextRaw, nextRaw.trim() !== String(value));
      }}
      onBlur={(e) => {
        commitDraft();
        onBlur?.(e);
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          commitDraft();
        }
        onKeyDown?.(e);
      }}
      className={cn("font-mono tabular-nums", className)}
    />
  );
}

export interface SearchInputProps
  extends Omit<React.ComponentProps<"input">, "value" | "onChange" | "type"> {
  /** 外部（如 URL SearchParams）同步的当前查询词。 */
  value: string;
  /** 防抖且中文 IME 合成结束后回调（原样保留尾随空格，由消费端 trim()）。 */
  onSearchChange: (nextRawQuery: string) => void;
  debounceMs?: number;
  clearLabel?: string;
}

/**
 * L2 URL 搜索框（保留尾随空格 + 中文输入法 IME 合成锁 + 一键零延迟清空）。
 */
function SearchInput({
  value,
  onSearchChange,
  debounceMs = 250,
  clearLabel = "清除搜索词",
  className,
  placeholder = "搜索…",
  ...props
}: SearchInputProps) {
  const [draft, setDraft] = React.useState<string | null>(null);
  const composingRef = React.useRef(false);

  const flush = useDebouncedCallback((val: string) => {
    onSearchChange(val);
    setDraft(null);
  }, debounceMs);

  const displayValue = draft ?? value;

  return (
    <div className={cn("relative flex w-full items-center", className)}>
      <SearchIcon
        aria-hidden="true"
        className="pointer-events-none absolute left-3 size-4 text-muted-foreground"
      />
      <Input
        {...props}
        type="search"
        value={displayValue}
        placeholder={placeholder}
        onCompositionStart={() => {
          composingRef.current = true;
        }}
        onCompositionEnd={(e) => {
          composingRef.current = false;
          flush(e.currentTarget.value);
        }}
        onChange={(e) => {
          const next = e.target.value;
          setDraft(next);
          if (!composingRef.current) {
            flush(next);
          }
        }}
        className="pl-9 pr-8 [&::-webkit-search-cancel-button]:hidden"
      />
      {displayValue.length > 0 && (
        <button
          type="button"
          aria-label={clearLabel}
          onClick={() => {
            flush.cancel();
            setDraft(null);
            onSearchChange("");
          }}
          className="absolute right-1.5 inline-flex size-6 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring"
        >
          <XIcon className="size-3.5" />
        </button>
      )}
    </div>
  );
}

export { Input, inputBaseClass, NumericDraftInput, PasswordInput, SearchInput };
