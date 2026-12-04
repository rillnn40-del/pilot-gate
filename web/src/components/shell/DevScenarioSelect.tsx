import { useQuery, useQueryClient } from "@tanstack/react-query";
import { FlaskConicalIcon } from "lucide-react";
import { toast } from "sonner";

import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { fetchMockScenario, switchMockScenario } from "@/shared/api";
import { queryKeys } from "@/shared/queryKeys";
import type { MockScenario } from "@/shared/types";

const SCENARIO_OPTIONS: ReadonlyArray<{ value: MockScenario; label: string }> = [
  { value: "default", label: "Mock: 默认常态" },
  { value: "empty", label: "Mock: 首屏空态" },
  { value: "filtered-empty", label: "Mock: 筛选无结果" },
  { value: "dense", label: "Mock: 高密度数据" },
  { value: "degraded", label: "Mock: 部分降级" },
  { value: "offline", label: "Mock: 断网 503" },
  { value: "session-expired", label: "Mock: 会话失效 401" },
];

/**
 * 开发态 6+1 类有状态 Mock 场景快切器（仅 import.meta.env.DEV 挂载，生产包经 DCE 自动剔除）。
 * DEV_MOCK_SCENARIO_SENTINEL
 */
export function DevScenarioSelect() {
  const queryClient = useQueryClient();

  const scenarioQuery = useQuery({
    queryKey: queryKeys.mockScenario,
    queryFn: ({ signal }) => fetchMockScenario(signal),
    staleTime: Number.POSITIVE_INFINITY,
    retry: false,
  });

  const currentScenario: MockScenario = scenarioQuery.data?.scenario ?? "default";

  const handleChange = async (next: string) => {
    const valid = SCENARIO_OPTIONS.find((opt) => opt.value === next)?.value;
    if (!valid) return;

    try {
      const res = await switchMockScenario(valid);
      queryClient.setQueryData(queryKeys.mockScenario, res);
      await queryClient.invalidateQueries({
        predicate: (q) => q.queryKey[0] !== "__mock",
      });
      const label = SCENARIO_OPTIONS.find((opt) => opt.value === valid)?.label ?? valid;
      toast.info(`已切换至「${label}」`);
    } catch {
      toast.error("切换开发态 Mock 场景失败");
    }
  };

  return (
    <Select value={currentScenario} onValueChange={(v) => void handleChange(v)}>
      <SelectTrigger
        aria-label="开发态 Mock 场景切换"
        className="hidden h-8 w-40 gap-1.5 px-2.5 text-xs xl:flex"
      >
        <FlaskConicalIcon className="size-3.5 shrink-0 text-brand" aria-hidden="true" />
        <SelectValue placeholder="Mock 场景" />
      </SelectTrigger>
      <SelectContent>
        {SCENARIO_OPTIONS.map((opt) => (
          <SelectItem key={opt.value} value={opt.value} className="text-xs">
            {opt.label}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}
