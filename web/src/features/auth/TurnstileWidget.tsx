import { RefreshCwIcon, ShieldAlertIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { Button } from "@/components/ui/button";
import type { ResolvedTheme } from "@/shared/theme";

const TURNSTILE_SCRIPT_SRC = "https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit";
const TURNSTILE_SCRIPT_TIMEOUT_MS = 15_000;

interface TurnstileRenderOptions {
  sitekey: string;
  action: "login" | "register";
  theme: ResolvedTheme;
  size: "normal" | "compact" | "flexible";
  callback: (token: string) => void;
  "expired-callback": () => void;
  "error-callback": () => boolean | void;
  "timeout-callback": () => void;
}

interface TurnstileApi {
  render: (container: HTMLElement, options: TurnstileRenderOptions) => string;
  reset: (widgetId: string) => void;
  remove: (widgetId: string) => void;
}

declare global {
  interface Window {
    turnstile?: TurnstileApi;
  }
}

export type TurnstileWidgetState = "loading" | "ready" | "verified" | "expired" | "error";

let turnstileScriptPromise: Promise<TurnstileApi> | null = null;

function readDocumentCspNonce(): string | null {
  if (typeof document === "undefined") return null;
  const scripts = document.querySelectorAll<HTMLScriptElement>("script");
  for (const script of scripts) {
    if (script.nonce && script.nonce.trim().length > 0) {
      return script.nonce.trim();
    }
  }
  return null;
}

function loadTurnstileScript(timeoutMs = TURNSTILE_SCRIPT_TIMEOUT_MS): Promise<TurnstileApi> {
  if (typeof window === "undefined") {
    return Promise.reject(new Error("Turnstile is unavailable outside browser environment"));
  }
  if (window.turnstile) {
    return Promise.resolve(window.turnstile);
  }
  if (turnstileScriptPromise) {
    return turnstileScriptPromise;
  }

  turnstileScriptPromise = new Promise<TurnstileApi>((resolve, reject) => {
    const existing = document.querySelector<HTMLScriptElement>(
      `script[src="${TURNSTILE_SCRIPT_SRC}"]`,
    );
    const script = existing ?? document.createElement("script");
    let settled = false;

    const cleanup = (removeNode: boolean) => {
      window.clearTimeout(timerId);
      script.removeEventListener("load", handleLoad);
      script.removeEventListener("error", handleError);
      if (removeNode) {
        turnstileScriptPromise = null;
        script.remove();
      }
    };

    const fail = (message: string) => {
      if (settled) return;
      settled = true;
      cleanup(true);
      reject(new Error(message));
    };

    const handleLoad = () => {
      if (settled) return;
      if (window.turnstile) {
        settled = true;
        cleanup(false);
        resolve(window.turnstile);
      } else {
        fail("人机验证组件初始化未完成");
      }
    };

    const handleError = () => {
      fail("人机验证脚本加载失败");
    };

    const timerId = window.setTimeout(() => {
      fail("人机验证脚本加载超时");
    }, timeoutMs);

    script.addEventListener("load", handleLoad, { once: true });
    script.addEventListener("error", handleError, { once: true });

    if (!existing) {
      script.src = TURNSTILE_SCRIPT_SRC;
      script.async = true;
      script.defer = true;
      const nonce = readDocumentCspNonce();
      if (nonce) {
        script.nonce = nonce;
      }
      document.head.appendChild(script);
    }
  });

  return turnstileScriptPromise;
}

export interface TurnstileWidgetProps {
  siteKey: string;
  action: "login" | "register";
  theme: ResolvedTheme;
  resetSignal: number;
  onTokenChange: (token: string | null) => void;
  onStateChange?: (state: TurnstileWidgetState) => void;
}

interface TurnstileWidgetBodyProps {
  siteKey: string;
  action: "login" | "register";
  theme: ResolvedTheme;
  onTokenChange: (token: string | null) => void;
  onStateChange?: (state: TurnstileWidgetState) => void;
  onRetry: () => void;
}

function TurnstileWidgetBody({
  siteKey,
  action,
  theme,
  onTokenChange,
  onStateChange,
  onRetry,
}: TurnstileWidgetBodyProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const callbacksRef = useRef({ onTokenChange, onStateChange });
  const [widgetState, setWidgetState] = useState<TurnstileWidgetState>("loading");

  useEffect(() => {
    callbacksRef.current = { onTokenChange, onStateChange };
  }, [onTokenChange, onStateChange]);

  useEffect(() => {
    let cancelled = false;
    let renderedWidgetId: string | null = null;

    const reportState = (next: TurnstileWidgetState) => {
      setWidgetState(next);
      callbacksRef.current.onStateChange?.(next);
    };

    // Synchronize parent state immediately on every widget mount/re-mount (e.g. theme/action/reset)
    // so stale verified tokens never outlive a recreated Turnstile instance.
    callbacksRef.current.onTokenChange(null);
    callbacksRef.current.onStateChange?.("loading");

    loadTurnstileScript()
      .then((api) => {
        if (cancelled) return;
        const container = containerRef.current;
        if (!container) return;
        container.replaceChildren();
        renderedWidgetId = api.render(container, {
          sitekey: siteKey,
          action,
          theme,
          size: "flexible",
          callback: (token: string) => {
            if (cancelled) return;
            callbacksRef.current.onTokenChange(token);
            reportState("verified");
          },
          "expired-callback": () => {
            if (cancelled) return;
            callbacksRef.current.onTokenChange(null);
            reportState("expired");
          },
          "timeout-callback": () => {
            if (cancelled) return;
            callbacksRef.current.onTokenChange(null);
            reportState("expired");
          },
          "error-callback": () => {
            if (cancelled) return true;
            callbacksRef.current.onTokenChange(null);
            reportState("error");
            return true;
          },
        });
        reportState("ready");
      })
      .catch(() => {
        if (cancelled) return;
        callbacksRef.current.onTokenChange(null);
        reportState("error");
      });

    return () => {
      cancelled = true;
      if (renderedWidgetId && window.turnstile) {
        try {
          window.turnstile.remove(renderedWidgetId);
        } catch {
          /* widget already disposed */
        }
      }
    };
  }, [siteKey, action, theme]);

  return (
    <div className="flex flex-col gap-1.5" aria-label="人机验证">
      <div
        data-testid="turnstile-container"
        className="relative flex min-h-[65px] w-full items-center justify-center rounded-md bg-sunken/60"
      >
        <div ref={containerRef} className="w-full" />
        {widgetState === "loading" && (
          <span
            className="pointer-events-none absolute inset-0 flex items-center justify-center text-xs text-muted-foreground"
            role="status"
          >
            正在加载安全验证…
          </span>
        )}
      </div>

      {widgetState === "expired" && (
        <div className="flex items-center justify-between gap-2 text-xs text-warn" role="alert">
          <span>安全验证已过期，请重新完成验证。</span>
          <Button type="button" variant="ghost" size="xs" onClick={onRetry}>
            <RefreshCwIcon className="size-3.5" aria-hidden="true" />
            <span>刷新验证</span>
          </Button>
        </div>
      )}

      {widgetState === "error" && (
        <div
          className="flex items-center justify-between gap-2 rounded-md bg-err-soft px-3 py-2 text-xs text-err"
          role="alert"
        >
          <span className="flex items-center gap-1.5">
            <ShieldAlertIcon className="size-3.5 shrink-0" aria-hidden="true" />
            <span>安全验证组件加载失败，请检查网络后重试。</span>
          </span>
          <Button type="button" variant="outline" size="xs" onClick={onRetry}>
            <RefreshCwIcon className="size-3.5" aria-hidden="true" />
            <span>重试</span>
          </Button>
        </div>
      )}
    </div>
  );
}

export function TurnstileWidget({
  siteKey,
  action,
  theme,
  resetSignal,
  onTokenChange,
  onStateChange,
}: TurnstileWidgetProps) {
  const [retrySeq, setRetrySeq] = useState(0);

  const handleRetry = () => {
    onTokenChange(null);
    onStateChange?.("loading");
    setRetrySeq((seq) => seq + 1);
  };

  return (
    <TurnstileWidgetBody
      key={`${siteKey}:${action}:${theme}:${resetSignal}:${retrySeq}`}
      siteKey={siteKey}
      action={action}
      theme={theme}
      onTokenChange={onTokenChange}
      onStateChange={onStateChange}
      onRetry={handleRetry}
    />
  );
}
