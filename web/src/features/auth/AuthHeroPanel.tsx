import { LogoTile } from "@/components/motifs/Logo";
import { PixelSunset } from "@/components/motifs/PixelSunset";
import { formatBrandWordmark, resolveSiteName } from "@/shared/format";

/**
 * 分屏登录页左侧主视觉区（严格遵循 sunset-paper-ui 04_layout_favicon_and_qa.md 规范）：
 * - 在暖纸浅色与暖黑深色双主题下始终保持深色暖黑底 (#0f0d0b / #181512) 与浅墨字 (#f5f1ea)；
 * - 承载全屏唯一一个大号像素落日（radius=16, cell=11, gap=3）。
 */
export function AuthHeroPanel() {
  const siteName = resolveSiteName();
  const brandWordmark = formatBrandWordmark(siteName);

  return (
    <aside
      aria-label={`${siteName} 产品定位说明`}
      className="hidden flex-col justify-between bg-[#0f0d0b] p-12 text-[#f5f1ea] lg:flex"
    >
      <div className="flex items-center justify-between gap-4">
        <div className="flex items-center gap-3">
          <LogoTile
            size={34}
            className="bg-[#181512] shadow-[0_0_0_1px_rgb(245_241_234/0.08)]"
          />
          <div className="flex flex-col">
            <span className="font-pixel text-pixel-lg tracking-[1px] text-[#f5f1ea]">
              {brandWordmark}
            </span>
            <span className="font-pixel text-pixel tracking-[1px] text-[#a39b90]">
              MULTI-PROTOCOL LLM GATEWAY
            </span>
          </div>
        </div>
        <span className="rounded-sm bg-[#181512] px-2 py-1 font-pixel text-pixel tracking-[1px] text-[#a39b90] shadow-[0_0_0_1px_rgb(245_241_234/0.08)]">
          SINGLE BINARY
        </span>
      </div>

      <div className="my-8 flex flex-1 items-center justify-center">
        <PixelSunset radius={16} cell={11} gap={3} className="h-auto max-w-full" />
      </div>

      <div className="flex max-w-xl flex-col gap-3">
        <span className="font-pixel text-pixel tracking-[1px] text-[#a39b90]">
          OPENAI &amp; ANTHROPIC /V1 · MULTI-TENANT SUB-KEYS · USAGE LEDGER
        </span>
        <h2 className="text-2xl font-semibold text-[#f5f1ea]">
          轻量化多租户 LLM 网关与虚拟子 Key 分发台
        </h2>
        <p className="text-base text-[#a39b90]">
          上游真实密钥经 AES-256-GCM 加密托管并支持首包前自动故障切换；下游分发受速率、模型白名单与消费配额约束的{" "}
          <code className="rounded-xs bg-[#181512] px-1.5 py-0.5 font-mono text-sm text-[#f5f1ea]">
            sk-pilot-
          </code>{" "}
          子密钥。
        </p>
      </div>
    </aside>
  );
}
