import { CheckIcon, ChevronsUpDownIcon, SparklesIcon } from "lucide-react";
import { useId, useState } from "react";

import { Badge } from "@/components/ui/badge";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { cn } from "@/lib/utils";
import { formatNanoUsd } from "@/shared/format";
import type { AvailableModelDto } from "@/shared/types";

import { resolveModelOptionList } from "./playgroundModel";

export interface ModelComboboxProps {
  id: string;
  value: string;
  models: readonly AvailableModelDto[];
  disabled?: boolean;
  onChange: (nextModelId: string) => void;
}

/**
 * L2 搜索型模型下拉框（Popover + Command，role="combobox"）：
 * - 弹层宽度绑定触发器宽度（--radix-popover-trigger-width）防长模型名截断；
 * - 等宽展示模型 ID 与百万 Token 输入/输出单价；
 * - 支持直接检索并回车选用渠道映射中的自定义模型 ID。
 */
export function ModelCombobox({
  id,
  value,
  models,
  disabled = false,
  onChange,
}: ModelComboboxProps) {
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");
  const listboxId = useId();

  const options = resolveModelOptionList(models, value);
  const selectedMeta = models.find((m) => m.modelId === value);
  const trimmedSearch = search.trim();
  const exactExists =
    trimmedSearch.length === 0 ||
    options.some((m) => m.modelId.toLowerCase() === trimmedSearch.toLowerCase());

  const handleSelect = (modelId: string) => {
    onChange(modelId);
    setOpen(false);
    setSearch("");
  };

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (!next) setSearch("");
      }}
    >
      <PopoverTrigger asChild>
        <button
          id={id}
          type="button"
          role="combobox"
          aria-expanded={open}
          aria-controls={listboxId}
          aria-label="选择目标调测模型"
          disabled={disabled}
          className={cn(
            "flex h-10 w-full items-center justify-between gap-3 rounded-md border border-input bg-card px-3 py-1.5 text-left text-base text-foreground transition-[border-color,box-shadow] duration-150 outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50 dark:bg-sunken",
          )}
        >
          <div className="flex min-w-0 flex-1 items-center gap-2">
            {value ? (
              <>
                <span className="truncate font-medium text-foreground">
                  {selectedMeta ? selectedMeta.displayName : value}
                </span>
                <Badge variant="outline" className="shrink-0 font-mono">
                  {value}
                </Badge>
              </>
            ) : (
              <span className="text-faint">选择或搜索可调测模型…</span>
            )}
          </div>

          <div className="flex shrink-0 items-center gap-2.5">
            {selectedMeta && (
              <span className="hidden font-mono text-xs tabular-nums text-muted-foreground sm:inline">
                入 {formatNanoUsd(selectedMeta.inputNanoPer1m)} · 出{" "}
                {formatNanoUsd(selectedMeta.outputNanoPer1m)} / 1M
              </span>
            )}
            <ChevronsUpDownIcon className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
          </div>
        </button>
      </PopoverTrigger>

      <PopoverContent
        align="start"
        className="w-[var(--radix-popover-trigger-width)] min-w-72 p-0"
      >
        <Command shouldFilter={true}>
          <CommandInput
            value={search}
            onValueChange={setSearch}
            placeholder="搜索模型名称、ID 或输入自定义模型名…"
          />
          <CommandList id={listboxId}>
            <CommandEmpty>未找到匹配模型，可直接输入自定义模型 ID。</CommandEmpty>

            <CommandGroup heading="网关已配置定价模型">
              {options.map((m) => {
                const isSelected = m.modelId === value;
                const isCustomRetained = !models.some((orig) => orig.modelId === m.modelId);
                return (
                  <CommandItem
                    key={m.modelId}
                    value={`${m.modelId} ${m.displayName}`}
                    onSelect={() => handleSelect(m.modelId)}
                    className="flex flex-wrap items-center justify-between gap-2 py-2"
                  >
                    <div className="flex min-w-0 items-center gap-2">
                      <CheckIcon
                        className={cn(
                          "size-4 shrink-0 text-brand",
                          isSelected ? "opacity-100" : "opacity-0",
                        )}
                        aria-hidden="true"
                      />
                      <span className="truncate font-medium text-popover-foreground">
                        {m.displayName}
                      </span>
                      <code className="rounded-xs bg-sunken px-1.5 py-0.5 font-mono text-xs text-ink-2">
                        {m.modelId}
                      </code>
                    </div>

                    <span className="ml-6 font-mono text-xs tabular-nums text-muted-foreground sm:ml-0">
                      {isCustomRetained
                        ? "按渠道模型映射计费"
                        : `入 ${formatNanoUsd(m.inputNanoPer1m)} · 出 ${formatNanoUsd(m.outputNanoPer1m)} / 1M`}
                    </span>
                  </CommandItem>
                );
              })}
            </CommandGroup>

            {!exactExists && (
              <CommandGroup heading="自定义映射模型 ID">
                <CommandItem
                  value={`custom:${trimmedSearch}`}
                  onSelect={() => handleSelect(trimmedSearch)}
                  className="flex items-center justify-between gap-2 py-2"
                >
                  <div className="flex min-w-0 items-center gap-2">
                    <SparklesIcon className="size-4 shrink-0 text-brand" aria-hidden="true" />
                    <span className="text-sm text-popover-foreground">使用自定义模型 ID：</span>
                    <code className="truncate rounded-xs bg-sunken px-1.5 py-0.5 font-mono text-xs text-foreground">
                      {trimmedSearch}
                    </code>
                  </div>
                </CommandItem>
              </CommandGroup>
            )}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  );
}
