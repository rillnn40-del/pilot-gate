import { z } from "zod";

import { ApiClientError } from "@/shared/api";

export type AuthFormMode = "login" | "register";

export function normalizeInviteCode(raw: string): string {
  return raw.toUpperCase().replace(/\s+/g, "");
}

export const loginFormSchema = z.object({
  email: z
    .string()
    .trim()
    .min(1, "请输入登录邮箱")
    .email("请输入合法的邮箱地址"),
  password: z.string().min(1, "请输入登录密码"),
});

export type LoginFormValues = z.infer<typeof loginFormSchema>;

export const registerFormSchema = z.object({
  inviteCode: z
    .string()
    .transform((v) => normalizeInviteCode(v))
    .pipe(z.string().min(4, "请输入有效的邀请码")),
  email: z
    .string()
    .trim()
    .min(1, "请输入注册邮箱")
    .email("请输入合法的邮箱地址"),
  displayName: z
    .string()
    .trim()
    .min(2, "显示名称至少 2 个字符")
    .max(40, "显示名称不超过 40 个字符"),
  password: z
    .string()
    .min(8, "密码至少需要 8 位字符")
    .max(128, "密码长度不超过 128 位字符"),
});

export type RegisterFormValues = z.infer<typeof registerFormSchema>;

export interface AuthErrorPresentation {
  bannerMessage: string;
  fields: Record<string, string>;
}

export function extractAuthErrorPresentation(error: unknown): AuthErrorPresentation {
  if (error instanceof ApiClientError) {
    if (error.code === "RATE_LIMITED" && error.retryAfterSec) {
      return {
        bannerMessage: `${error.message}（建议等待 ${error.retryAfterSec} 秒后重试）`,
        fields: error.fields ?? {},
      };
    }
    return {
      bannerMessage: error.message,
      fields: error.fields ?? {},
    };
  }
  return {
    bannerMessage: "无法连接管控面接口，请检查网络或服务运行状态后重试。",
    fields: {},
  };
}
