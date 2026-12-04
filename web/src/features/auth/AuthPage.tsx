import { LaptopIcon, MoonIcon, OctagonXIcon, SunIcon } from "lucide-react";
import { useState } from "react";
import { useForm } from "react-hook-form";

import { LogoTile } from "@/components/motifs/Logo";
import { Button } from "@/components/ui/button";
import { Input, PasswordInput } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { loginWithPassword, registerWithInvite } from "@/shared/api";
import {
  formatBrandWordmark,
  resolveSiteName,
  resolveTurnstileSiteKey,
} from "@/shared/format";
import { type ThemeMode, useTheme } from "@/shared/theme";
import type { BootstrapResponse } from "@/shared/types";

import { AuthHeroPanel } from "./AuthHeroPanel";
import {
  type AuthFormMode,
  extractAuthErrorPresentation,
  loginFormResolver,
  type LoginFormValues,
  normalizeInviteCode,
  registerFormResolver,
  type RegisterFormValues,
} from "./authSchemas";
import { DevDemoBar, type DevDemoPreset } from "./DevDemoBar";
import { TurnstileWidget, type TurnstileWidgetState } from "./TurnstileWidget";

export interface AuthPageProps {
  onAuthenticated: (boot: BootstrapResponse) => void;
}

export function AuthPage({ onAuthenticated }: AuthPageProps) {
  const { mode: themeMode, resolved: resolvedTheme, setMode: setThemeMode } = useTheme();
  const brandWordmark = formatBrandWordmark(resolveSiteName());
  const turnstileSiteKey = resolveTurnstileSiteKey();

  const [formMode, setFormMode] = useState<AuthFormMode>("login");
  const [loginErrorBanner, setLoginErrorBanner] = useState<string | null>(null);
  const [registerErrorBanner, setRegisterErrorBanner] = useState<string | null>(null);
  const [turnstileToken, setTurnstileToken] = useState<string | null>(null);
  const [turnstileState, setTurnstileState] = useState<TurnstileWidgetState>("loading");
  const [turnstileResetSeq, setTurnstileResetSeq] = useState(0);

  const resetTurnstile = () => {
    if (!turnstileSiteKey) return;
    setTurnstileToken(null);
    setTurnstileResetSeq((seq) => seq + 1);
  };

  const loginForm = useForm<LoginFormValues>({
    resolver: loginFormResolver,
    defaultValues: {
      email: "",
      password: "",
    },
  });

  const registerForm = useForm<RegisterFormValues>({
    resolver: registerFormResolver,
    defaultValues: {
      inviteCode: "",
      email: "",
      displayName: "",
      password: "",
    },
  });

  const handleModeChange = (next: string) => {
    if (next === "login" || next === "register") {
      setFormMode(next);
      setLoginErrorBanner(null);
      setRegisterErrorBanner(null);
      setTurnstileToken(null);
    }
  };

  const handleApplyDevPreset = (preset: DevDemoPreset) => {
    setLoginErrorBanner(null);
    setRegisterErrorBanner(null);
    setFormMode(preset.mode);

    if (preset.mode === "login") {
      loginForm.reset({
        email: preset.email,
        password: preset.password,
      });
    } else {
      registerForm.reset({
        inviteCode: preset.inviteCode ?? "",
        email: preset.email,
        displayName: preset.displayName ?? "",
        password: preset.password,
      });
    }
  };

  const onSubmitLogin = loginForm.handleSubmit(async (values) => {
    setLoginErrorBanner(null);
    if (turnstileSiteKey && !turnstileToken) {
      setLoginErrorBanner("请先完成安全验证后再登录。");
      return;
    }
    try {
      const boot = await loginWithPassword({
        email: values.email.trim(),
        password: values.password,
        ...(turnstileToken ? { turnstileToken } : {}),
      });
      onAuthenticated(boot);
    } catch (err) {
      resetTurnstile();
      const { bannerMessage, fields } = extractAuthErrorPresentation(err);
      for (const [key, msg] of Object.entries(fields)) {
        if (key === "email" || key === "password") {
          loginForm.setError(key, { message: msg });
        }
      }
      setLoginErrorBanner(bannerMessage);
    }
  });

  const onSubmitRegister = registerForm.handleSubmit(async (values) => {
    setRegisterErrorBanner(null);
    if (turnstileSiteKey && !turnstileToken) {
      setRegisterErrorBanner("请先完成安全验证后再提交开户。");
      return;
    }
    try {
      const boot = await registerWithInvite({
        inviteCode: normalizeInviteCode(values.inviteCode),
        email: values.email.trim(),
        displayName: values.displayName.trim(),
        password: values.password,
        ...(turnstileToken ? { turnstileToken } : {}),
      });
      onAuthenticated(boot);
    } catch (err) {
      resetTurnstile();
      const { bannerMessage, fields } = extractAuthErrorPresentation(err);
      for (const [key, msg] of Object.entries(fields)) {
        if (
          key === "inviteCode" ||
          key === "email" ||
          key === "displayName" ||
          key === "password"
        ) {
          registerForm.setError(key, { message: msg });
        }
      }
      setRegisterErrorBanner(bannerMessage);
    }
  });

  const isLogin = formMode === "login";
  const activeBanner = isLogin ? loginErrorBanner : registerErrorBanner;
  const requiresCaptcha = turnstileSiteKey !== null;
  const isCaptchaBlocked = requiresCaptcha && turnstileToken === null;
  const captchaHintText =
    turnstileState === "loading"
      ? "正在加载安全验证组件，完成后即可提交。"
      : turnstileState === "expired"
        ? "安全验证已过期，请重新完成上方验证。"
        : turnstileState === "error"
          ? "安全验证加载失败，请点击上方「重试」后再提交。"
          : "请先完成上方安全验证后再提交。";

  return (
    <div className="grid min-h-dvh bg-background text-foreground lg:grid-cols-[minmax(0,1.1fr)_minmax(0,1fr)]">
      <AuthHeroPanel />

      <div className="flex min-h-dvh flex-col justify-between px-4 py-6 sm:px-8 lg:px-10">
        <div className="flex items-center justify-between gap-3">
          <div className="flex items-center gap-2.5 lg:hidden">
            <LogoTile size={30} />
            <span className="font-pixel text-pixel-lg tracking-[1px] text-foreground">
              {brandWordmark}
            </span>
          </div>

          <ToggleGroup
            type="single"
            size="sm"
            aria-label="界面主题切换"
            value={themeMode}
            onValueChange={(val) => {
              if (val === "system" || val === "light" || val === "dark") {
                setThemeMode(val as ThemeMode);
              }
            }}
            className="ml-auto"
          >
            <ToggleGroupItem value="system" aria-label="跟随系统主题">
              <LaptopIcon />
              <span>系统</span>
            </ToggleGroupItem>
            <ToggleGroupItem value="light" aria-label="暖纸浅色主题">
              <SunIcon />
              <span>暖纸</span>
            </ToggleGroupItem>
            <ToggleGroupItem value="dark" aria-label="暖黑深色主题">
              <MoonIcon />
              <span>暖黑</span>
            </ToggleGroupItem>
          </ToggleGroup>
        </div>

        <main id="main" className="mx-auto my-8 flex w-full max-w-md flex-col gap-4">
          <section className="surface flex flex-col gap-5 p-6 sm:p-8">
            <header className="flex flex-col gap-1.5">
              <span className="eyebrow">
                {isLogin ? "AUTHENTICATION" : "INVITE ONBOARDING"}
              </span>
              <h1 className="text-xl font-semibold text-foreground">
                {isLogin ? "登录控制台" : "凭邀请码开通账号"}
              </h1>
              <p className="text-sm text-muted-foreground">
                {isLogin
                  ? "验证账号以管理虚拟子密钥、核销充值码与实时调测模型。"
                  : "核销一次性邀请码并立即建立租户工作台会话。"}
              </p>
            </header>

            <ToggleGroup
              type="single"
              aria-label="认证方式切换"
              value={formMode}
              onValueChange={handleModeChange}
              className="grid w-full grid-cols-2"
            >
              <ToggleGroupItem value="login" className="w-full">
                账号登录
              </ToggleGroupItem>
              <ToggleGroupItem value="register" className="w-full">
                凭邀请码开户
              </ToggleGroupItem>
            </ToggleGroup>

            {activeBanner && (
              <div
                role="alert"
                className="flex items-start gap-2 rounded-md bg-err-soft px-3 py-2.5 text-xs text-err"
              >
                <OctagonXIcon className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
                <span className="min-w-0 break-words font-medium">{activeBanner}</span>
              </div>
            )}

            {isLogin ? (
              <form
                key="login-form"
                noValidate
                onSubmit={(e) => void onSubmitLogin(e)}
                className="flex flex-col gap-4"
              >
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="login-email">邮箱地址</Label>
                  <Input
                    id="login-email"
                    type="email"
                    autoComplete="email"
                    spellCheck={false}
                    placeholder="you@pilot.local"
                    aria-invalid={Boolean(loginForm.formState.errors.email) || undefined}
                    {...loginForm.register("email")}
                  />
                  {loginForm.formState.errors.email?.message && (
                    <p className="text-xs text-err" role="alert">
                      {loginForm.formState.errors.email.message}
                    </p>
                  )}
                </div>

                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="login-password">登录密码</Label>
                  <PasswordInput
                    id="login-password"
                    autoComplete="current-password"
                    placeholder="输入账号密码"
                    aria-invalid={Boolean(loginForm.formState.errors.password) || undefined}
                    {...loginForm.register("password")}
                  />
                  {loginForm.formState.errors.password?.message && (
                    <p className="text-xs text-err" role="alert">
                      {loginForm.formState.errors.password.message}
                    </p>
                  )}
                </div>

                {turnstileSiteKey && (
                  <TurnstileWidget
                    siteKey={turnstileSiteKey}
                    action="login"
                    theme={resolvedTheme}
                    resetSignal={turnstileResetSeq}
                    onTokenChange={setTurnstileToken}
                    onStateChange={setTurnstileState}
                  />
                )}

                <div className="mt-1 flex flex-col gap-1.5">
                  <span
                    tabIndex={isCaptchaBlocked ? 0 : undefined}
                    aria-describedby={isCaptchaBlocked ? "login-captcha-hint" : undefined}
                    title={isCaptchaBlocked ? captchaHintText : undefined}
                    className="block w-full rounded-md focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  >
                    <Button
                      type="submit"
                      variant="cta"
                      size="lg"
                      disabled={isCaptchaBlocked}
                      loading={loginForm.formState.isSubmitting}
                      className="w-full"
                    >
                      {loginForm.formState.isSubmitting ? "正在验证身份…" : "登录进入工作台"}
                    </Button>
                  </span>
                  {isCaptchaBlocked && (
                    <p
                      id="login-captcha-hint"
                      className="text-center text-xs text-muted-foreground"
                    >
                      {captchaHintText}
                    </p>
                  )}
                </div>
              </form>
            ) : (
              <form
                key="register-form"
                noValidate
                onSubmit={(e) => void onSubmitRegister(e)}
                className="flex flex-col gap-4"
              >
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="register-invite">一次性邀请码</Label>
                  <Input
                    id="register-invite"
                    type="text"
                    autoComplete="off"
                    spellCheck={false}
                    placeholder="PILOT-INV-XXXX"
                    className="font-mono tracking-[1px] uppercase"
                    aria-invalid={Boolean(registerForm.formState.errors.inviteCode) || undefined}
                    {...registerForm.register("inviteCode", {
                      onChange: (e) => {
                        const formatted = normalizeInviteCode(String(e.target.value ?? ""));
                        registerForm.setValue("inviteCode", formatted, {
                          shouldValidate: registerForm.formState.isSubmitted,
                        });
                      },
                    })}
                  />
                  {registerForm.formState.errors.inviteCode?.message && (
                    <p className="text-xs text-err" role="alert">
                      {registerForm.formState.errors.inviteCode.message}
                    </p>
                  )}
                </div>

                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="register-email">邮箱地址</Label>
                  <Input
                    id="register-email"
                    type="email"
                    autoComplete="email"
                    spellCheck={false}
                    placeholder="member@pilot.local"
                    aria-invalid={Boolean(registerForm.formState.errors.email) || undefined}
                    {...registerForm.register("email")}
                  />
                  {registerForm.formState.errors.email?.message && (
                    <p className="text-xs text-err" role="alert">
                      {registerForm.formState.errors.email.message}
                    </p>
                  )}
                </div>

                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="register-display-name">显示名称</Label>
                  <Input
                    id="register-display-name"
                    type="text"
                    autoComplete="name"
                    placeholder="例如：Alice Chen"
                    aria-invalid={Boolean(registerForm.formState.errors.displayName) || undefined}
                    {...registerForm.register("displayName")}
                  />
                  {registerForm.formState.errors.displayName?.message && (
                    <p className="text-xs text-err" role="alert">
                      {registerForm.formState.errors.displayName.message}
                    </p>
                  )}
                </div>

                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="register-password">设置密码</Label>
                  <PasswordInput
                    id="register-password"
                    autoComplete="new-password"
                    placeholder="至少 8 位字符"
                    aria-invalid={Boolean(registerForm.formState.errors.password) || undefined}
                    {...registerForm.register("password")}
                  />
                  {registerForm.formState.errors.password?.message && (
                    <p className="text-xs text-err" role="alert">
                      {registerForm.formState.errors.password.message}
                    </p>
                  )}
                </div>

                {turnstileSiteKey && (
                  <TurnstileWidget
                    siteKey={turnstileSiteKey}
                    action="register"
                    theme={resolvedTheme}
                    resetSignal={turnstileResetSeq}
                    onTokenChange={setTurnstileToken}
                    onStateChange={setTurnstileState}
                  />
                )}

                <div className="mt-1 flex flex-col gap-1.5">
                  <span
                    tabIndex={isCaptchaBlocked ? 0 : undefined}
                    aria-describedby={isCaptchaBlocked ? "register-captcha-hint" : undefined}
                    title={isCaptchaBlocked ? captchaHintText : undefined}
                    className="block w-full rounded-md focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  >
                    <Button
                      type="submit"
                      variant="cta"
                      size="lg"
                      disabled={isCaptchaBlocked}
                      loading={registerForm.formState.isSubmitting}
                      className="w-full"
                    >
                      {registerForm.formState.isSubmitting ? "正在核销开户…" : "核销邀请码并开户"}
                    </Button>
                  </span>
                  {isCaptchaBlocked && (
                    <p
                      id="register-captcha-hint"
                      className="text-center text-xs text-muted-foreground"
                    >
                      {captchaHintText}
                    </p>
                  )}
                </div>
              </form>
            )}

            {import.meta.env.DEV && <DevDemoBar onApplyPreset={handleApplyDevPreset} />}
          </section>

          <p className="text-center text-xs text-muted-foreground">
            会话经 HttpOnly Cookie 与同源双重 CSRF 保护 · 数据面{" "}
            <code className="font-mono">/v1</code> 仅校验 Bearer 虚拟子密钥
          </p>
        </main>

        <div aria-hidden="true" className="h-2" />
      </div>
    </div>
  );
}
