import { CheckIcon, CopyIcon, RefreshCwIcon, ShieldCheckIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { ErrorBoundary } from "react-error-boundary";
import { toast } from "sonner";

import { Button, IconAction } from "@/components/ui/button";
import { Panel } from "@/components/ui/panel";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { getAnthropicBaseUrl, getDataPlaneBaseUrl } from "@/shared/api";
import { copyText } from "@/shared/format";

import {
  buildAnthropicSdkTokens,
  buildClaudeCurlTokens,
  buildCurlTokens,
  buildPythonSdkTokens,
  type CodeSnippetLang,
  type CodeTokenKind,
  type PlaygroundDraft,
  tokensToPlainText,
} from "./playgroundModel";

const CODE_TOKEN_CLASS: Record<CodeTokenKind, string> = {
  plain: "text-code-ink",
  str: "text-code-str",
  key: "text-code-key",
  kw: "text-code-kw",
  flag: "text-code-flag",
};

const CODE_LANG_META: Record<
  CodeSnippetLang,
  { header: string; toastLabel: string; copyAria: string; preAria: string }
> = {
  curl: {
    header: "OPENAI CURL · /V1/CHAT/COMPLETIONS",
    toastLabel: "OpenAI cURL",
    copyAria: "复制 OpenAI cURL 代码片段",
    preAria: "OpenAI cURL 接入代码",
  },
  python: {
    header: "PYTHON · OPENAI SDK",
    toastLabel: "Python OpenAI SDK",
    copyAria: "复制 Python OpenAI SDK 代码片段",
    preAria: "Python OpenAI SDK 接入代码",
  },
  "claude-curl": {
    header: "CLAUDE CURL · /V1/MESSAGES",
    toastLabel: "Claude 原生 cURL",
    copyAria: "复制 Claude 原生 cURL 代码片段",
    preAria: "Claude 原生 cURL 接入代码",
  },
  "anthropic-python": {
    header: "PYTHON · ANTHROPIC SDK",
    toastLabel: "Python Anthropic SDK",
    copyAria: "复制 Python Anthropic SDK 代码片段",
    preAria: "Python Anthropic SDK 接入代码",
  },
};

function isCodeSnippetLang(val: string): val is CodeSnippetLang {
  return (
    val === "curl" ||
    val === "python" ||
    val === "claude-curl" ||
    val === "anthropic-python"
  );
}

export interface CodePreviewPanelProps {
  draft: PlaygroundDraft;
  keyMask: string | null;
  codeLang: CodeSnippetLang;
  onCodeLangChange: (nextLang: CodeSnippetLang) => void;
}

function CodePreviewBody({
  draft,
  keyMask,
  codeLang,
  onCodeLangChange,
}: CodePreviewPanelProps) {
  const [copiedCode, setCopiedCode] = useState(false);
  const [copiedEndpoint, setCopiedEndpoint] = useState<"openai" | "anthropic" | null>(null);
  const codeTimerRef = useRef<number | null>(null);
  const urlTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (codeTimerRef.current !== null) window.clearTimeout(codeTimerRef.current);
      if (urlTimerRef.current !== null) window.clearTimeout(urlTimerRef.current);
    };
  }, []);

  const openaiBaseUrl = getDataPlaneBaseUrl();
  const anthropicBaseUrl = getAnthropicBaseUrl();
  const langMeta = CODE_LANG_META[codeLang];

  const tokens =
    codeLang === "python"
      ? buildPythonSdkTokens({ baseUrl: openaiBaseUrl, draft, keyMask })
      : codeLang === "claude-curl"
        ? buildClaudeCurlTokens({ baseUrl: anthropicBaseUrl, draft, keyMask })
        : codeLang === "anthropic-python"
          ? buildAnthropicSdkTokens({ baseUrl: anthropicBaseUrl, draft, keyMask })
          : buildCurlTokens({ baseUrl: openaiBaseUrl, draft, keyMask });

  const handleCopyCode = async () => {
    const rawText = tokensToPlainText(tokens);
    const ok = await copyText(rawText);
    if (ok) {
      setCopiedCode(true);
      if (codeTimerRef.current !== null) window.clearTimeout(codeTimerRef.current);
      codeTimerRef.current = window.setTimeout(() => {
        setCopiedCode(false);
        codeTimerRef.current = null;
      }, 1600);
      toast.success(`已复制 ${langMeta.toastLabel} 接入代码`, {
        description: "安全策略已将密钥保留为脱敏掩码，请在本地环境变量中替换为完整 sk-pilot-... 密钥。",
      });
    } else {
      toast.error("剪贴板不可用，请在代码框内手动选中复制");
    }
  };

  const handleCopyEndpoint = async (protocol: "openai" | "anthropic") => {
    const targetUrl = protocol === "anthropic" ? anthropicBaseUrl : openaiBaseUrl;
    const ok = await copyText(targetUrl);
    if (ok) {
      setCopiedEndpoint(protocol);
      if (urlTimerRef.current !== null) window.clearTimeout(urlTimerRef.current);
      urlTimerRef.current = window.setTimeout(() => {
        setCopiedEndpoint(null);
        urlTimerRef.current = null;
      }, 1600);
      toast.success(
        protocol === "anthropic"
          ? "已复制 Claude / Anthropic Base URL（不含 /v1）"
          : "已复制网关 OpenAI 兼容 Base URL",
        { description: targetUrl },
      );
    } else {
      toast.error("复制网关地址失败", { description: targetUrl });
    }
  };

  return (
    <Panel
      eyebrow="SDK & CURL SNIPPET"
      title="结构化接入代码预览"
      description="原生支持 OpenAI（/v1/chat/completions、/v1/responses）与 Claude（/v1/messages）双协议格式，随当前参数实时同步。"
      action={
        <ToggleGroup
          type="single"
          size="sm"
          value={codeLang}
          onValueChange={(val) => {
            if (isCodeSnippetLang(val)) {
              onCodeLangChange(val);
            }
          }}
          aria-label="选择接入代码协议与语言"
          className="flex-wrap"
        >
          <ToggleGroupItem value="curl">OpenAI cURL</ToggleGroupItem>
          <ToggleGroupItem value="python">OpenAI SDK</ToggleGroupItem>
          <ToggleGroupItem value="claude-curl">Claude cURL</ToggleGroupItem>
          <ToggleGroupItem value="anthropic-python">Claude SDK</ToggleGroupItem>
        </ToggleGroup>
      }
      bodyClassName="gap-3.5"
    >
      {/* 双协议数据面网关端点快拷条 */}
      <div className="grid gap-2 sm:grid-cols-2">
        <div className="flex items-center justify-between gap-2 rounded-lg bg-sunken px-3 py-2 text-xs">
          <div className="min-w-0">
            <span className="text-muted-foreground">OpenAI / Codex：</span>
            <code className="ml-1 break-all font-mono text-foreground">{openaiBaseUrl}</code>
          </div>
          <IconAction
            label="复制 OpenAI /v1 Base URL"
            size="icon-xs"
            onClick={() => void handleCopyEndpoint("openai")}
          >
            {copiedEndpoint === "openai" ? (
              <CheckIcon className="size-3.5 text-ok" />
            ) : (
              <CopyIcon className="size-3.5" />
            )}
          </IconAction>
        </div>

        <div className="flex items-center justify-between gap-2 rounded-lg bg-sunken px-3 py-2 text-xs">
          <div className="min-w-0">
            <span className="text-muted-foreground">Claude / Anthropic：</span>
            <code className="ml-1 break-all font-mono text-foreground">{anthropicBaseUrl}</code>
            <span className="ml-1.5 text-muted-foreground">（自动拼 /v1/messages）</span>
          </div>
          <IconAction
            label="复制 Claude / Anthropic Base URL"
            size="icon-xs"
            onClick={() => void handleCopyEndpoint("anthropic")}
          >
            {copiedEndpoint === "anthropic" ? (
              <CheckIcon className="size-3.5 text-ok" />
            ) : (
              <CopyIcon className="size-3.5" />
            )}
          </IconAction>
        </div>
      </div>

      {/* 零内联 HTML 拼接结构化四色语法高亮代码面板 */}
      <div className="rounded-lg bg-code p-3.5 text-code-ink">
        <div className="mb-2.5 flex items-center justify-between gap-2 border-b border-code-line pb-2">
          <span className="font-pixel text-pixel tracking-[1px] text-code-str">
            {langMeta.header}
          </span>
          <button
            type="button"
            onClick={() => void handleCopyCode()}
            aria-label={langMeta.copyAria}
            className="inline-flex items-center gap-1 rounded-sm px-2 py-0.5 text-xs text-code-ink transition-colors hover:bg-white/10 focus-visible:outline-2 focus-visible:outline-ring"
          >
            {copiedCode ? (
              <CheckIcon className="size-3.5 text-code-kw" aria-hidden="true" />
            ) : (
              <CopyIcon className="size-3.5" aria-hidden="true" />
            )}
            <span>{copiedCode ? "已复制" : "复制代码"}</span>
          </button>
        </div>

        <pre
          tabIndex={0}
          aria-label={langMeta.preAria}
          className="max-h-[26rem] overflow-auto rounded-xs font-mono text-xs leading-5 focus-visible:outline-2 focus-visible:outline-ring"
        >
          <code>
            {tokens.map((tok, index) => (
              <span key={index} className={CODE_TOKEN_CLASS[tok.kind]}>
                {tok.text}
              </span>
            ))}
          </code>
        </pre>
      </div>

      {/* 密钥零明文渲染安全说明 */}
      <div className="flex items-start gap-2 rounded-lg bg-sunken px-3 py-2.5 text-xs text-ink-2">
        <ShieldCheckIcon className="mt-0.5 size-4 shrink-0 text-ok" aria-hidden="true" />
        <span>
          预览区仅渲染脱敏掩码（如{" "}
          <code className="font-mono text-foreground">sk-pilot-7f3a...9c1d</code>
          ），即使处于粘贴明文模式亦绝不在页面 DOM 中回显完整密钥。
        </span>
      </div>
    </Panel>
  );
}

export function CodePreviewPanel(props: CodePreviewPanelProps) {
  return (
    <ErrorBoundary
      resetKeys={[props.codeLang, props.draft.model, props.draft.credentialMode]}
      fallbackRender={({ error, resetErrorBoundary }) => (
        <Panel eyebrow="PREVIEW GUARD" title="代码预览区块渲染异常" errorHighlight>
          <p className="text-sm text-err">
            {error instanceof Error ? error.message : "结构化代码分词预览发生异常"}
          </p>
          <div className="mt-3">
            <Button variant="outline" size="sm" onClick={resetErrorBoundary}>
              <RefreshCwIcon className="size-3.5" />
              <span>重试渲染预览</span>
            </Button>
          </div>
        </Panel>
      )}
    >
      <CodePreviewBody {...props} />
    </ErrorBoundary>
  );
}
