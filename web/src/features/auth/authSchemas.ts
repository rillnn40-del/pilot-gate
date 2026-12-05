import type { FieldErrors, Resolver } from "react-hook-form";

import { ApiClientError } from "@/shared/api";

export type AuthFormMode = "login" | "register";

export interface LoginFormValues {
  email: string;
  password: string;
}

export interface RegisterFormValues {
  inviteCode: string;
  email: string;
  displayName: string;
  password: string;
}

export function normalizeInviteCode(raw: string): string {
  return raw.toUpperCase().replace(/\s+/g, "");
}

function isValidEmailAddress(trimmed: string): boolean {
  if (trimmed.length === 0 || /\s/.test(trimmed)) {
    return false;
  }
  const atIndex = trimmed.indexOf("@");
  if (atIndex <= 0 || atIndex !== trimmed.lastIndexOf("@")) {
    return false;
  }
  const local = trimmed.slice(0, atIndex);
  const domain = trimmed.slice(atIndex + 1);
  if (
    local.length === 0 ||
    local.startsWith(".") ||
    local.endsWith(".") ||
    local.includes("..")
  ) {
    return false;
  }
  if (
    domain.length < 3 ||
    !domain.includes(".") ||
    domain.startsWith(".") ||
    domain.endsWith(".") ||
    domain.includes("..") ||
    domain.startsWith("-") ||
    domain.endsWith("-")
  ) {
    return false;
  }
  return true;
}

export type ValidationOutcome<T> =
  | { ok: true; data: T }
  | { ok: false; errors: Partial<Record<keyof T, string>> };

export function validateLoginValues(raw: LoginFormValues): ValidationOutcome<LoginFormValues> {
  const errors: Partial<Record<keyof LoginFormValues, string>> = {};
  const trimmedEmail = raw.email.trim();

  if (trimmedEmail.length === 0) {
    errors.email = "请输入登录邮箱";
  } else if (!isValidEmailAddress(trimmedEmail)) {
    errors.email = "请输入合法的邮箱地址";
  }

  if (raw.password.length === 0) {
    errors.password = "请输入登录密码";
  }

  if (errors.email || errors.password) {
    return { ok: false, errors };
  }

  return {
    ok: true,
    data: {
      email: trimmedEmail,
      password: raw.password,
    },
  };
}

export function validateRegisterValues(
  raw: RegisterFormValues,
): ValidationOutcome<RegisterFormValues> {
  const errors: Partial<Record<keyof RegisterFormValues, string>> = {};
  const normalizedInvite = normalizeInviteCode(raw.inviteCode);
  const trimmedEmail = raw.email.trim();
  const trimmedDisplayName = raw.displayName.trim();

  if (normalizedInvite.length < 4) {
    errors.inviteCode = "请输入有效的邀请码";
  }

  if (trimmedEmail.length === 0) {
    errors.email = "请输入注册邮箱";
  } else if (!isValidEmailAddress(trimmedEmail)) {
    errors.email = "请输入合法的邮箱地址";
  }

  if (trimmedDisplayName.length < 2) {
    errors.displayName = "显示名称至少 2 个字符";
  } else if (trimmedDisplayName.length > 40) {
    errors.displayName = "显示名称不超过 40 个字符";
  }

  if (raw.password.length < 8) {
    errors.password = "密码至少需要 8 位字符";
  } else if (raw.password.length > 128) {
    errors.password = "密码长度不超过 128 位字符";
  }

  if (errors.inviteCode || errors.email || errors.displayName || errors.password) {
    return { ok: false, errors };
  }

  return {
    ok: true,
    data: {
      inviteCode: normalizedInvite,
      email: trimmedEmail,
      displayName: trimmedDisplayName,
      password: raw.password,
    },
  };
}

export const loginFormResolver: Resolver<LoginFormValues> = (values) => {
  const result = validateLoginValues(values);
  if (result.ok) {
    return {
      values: result.data,
      errors: {},
    };
  }
  const fieldErrors: FieldErrors<LoginFormValues> = {};
  if (result.errors.email) {
    fieldErrors.email = { type: "validation", message: result.errors.email };
  }
  if (result.errors.password) {
    fieldErrors.password = { type: "validation", message: result.errors.password };
  }
  return {
    values: {},
    errors: fieldErrors,
  };
};

export const registerFormResolver: Resolver<RegisterFormValues> = (values) => {
  const result = validateRegisterValues(values);
  if (result.ok) {
    return {
      values: result.data,
      errors: {},
    };
  }
  const fieldErrors: FieldErrors<RegisterFormValues> = {};
  if (result.errors.inviteCode) {
    fieldErrors.inviteCode = { type: "validation", message: result.errors.inviteCode };
  }
  if (result.errors.email) {
    fieldErrors.email = { type: "validation", message: result.errors.email };
  }
  if (result.errors.displayName) {
    fieldErrors.displayName = { type: "validation", message: result.errors.displayName };
  }
  if (result.errors.password) {
    fieldErrors.password = { type: "validation", message: result.errors.password };
  }
  return {
    values: {},
    errors: fieldErrors,
  };
};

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
    if (error.code === "CAPTCHA_REQUIRED") {
      return {
        bannerMessage: error.message || "请先完成安全验证后再提交。",
        fields: error.fields ?? {},
      };
    }
    if (error.code === "CAPTCHA_FAILED") {
      return {
        bannerMessage: error.message || "安全验证未通过或已过期，请重新完成验证。",
        fields: error.fields ?? {},
      };
    }
    if (error.code === "CAPTCHA_UNAVAILABLE") {
      return {
        bannerMessage: error.message || "安全验证服务暂时不可用，请稍后重试。",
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
