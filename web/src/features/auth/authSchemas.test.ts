import { describe, expect, it } from "vitest";

import { ApiClientError } from "@/shared/api";

import {
  extractAuthErrorPresentation,
  loginFormResolver,
  normalizeInviteCode,
  registerFormResolver,
  validateLoginValues,
  validateRegisterValues,
} from "./authSchemas";

describe("authSchemas.ts — 登录与邀请码开户纯函数校验、Resolver 映射与大写规范化", () => {
  it("准确校验登录字段边界、保留精确中文提示文案并映射 react-hook-form Resolver", async () => {
    expect(validateLoginValues({ email: "   ", password: "" })).toEqual({
      ok: false,
      errors: {
        email: "请输入登录邮箱",
        password: "请输入登录密码",
      },
    });

    for (const invalidEmail of ["bad", "a@com", "a@.com", "a@b.", "@pilot.local", "a b@c.com"]) {
      const res = validateLoginValues({ email: invalidEmail, password: "secret" });
      expect(res.ok).toBe(false);
      if (!res.ok) {
        expect(res.errors.email).toBe("请输入合法的邮箱地址");
      }
    }

    const okLogin = validateLoginValues({
      email: "  admin@pilot.local ",
      password: "pilot-admin-123",
    });
    expect(okLogin).toEqual({
      ok: true,
      data: {
        email: "admin@pilot.local",
        password: "pilot-admin-123",
      },
    });

    const resolverErr = await loginFormResolver(
      { email: "bad", password: "" },
      undefined,
      { criteriaMode: "firstError", fields: {}, shouldUseNativeValidation: false },
    );
    expect(resolverErr.errors.email?.message).toBe("请输入合法的邮箱地址");
    expect(resolverErr.errors.password?.message).toBe("请输入登录密码");
  });

  it("准确校验邀请码注册表单边界、长度上下限与邀请码去空大写转换", async () => {
    expect(normalizeInviteCode("  pilot-inv-2026a ")).toBe("PILOT-INV-2026A");

    const invalidReg = validateRegisterValues({
      inviteCode: " ab ",
      email: "",
      displayName: "A",
      password: "short",
    });
    expect(invalidReg).toEqual({
      ok: false,
      errors: {
        inviteCode: "请输入有效的邀请码",
        email: "请输入注册邮箱",
        displayName: "显示名称至少 2 个字符",
        password: "密码至少需要 8 位字符",
      },
    });

    const tooLongReg = validateRegisterValues({
      inviteCode: "PILOT-INV-2026A",
      email: "bob@pilot.local",
      displayName: "B".repeat(41),
      password: "p".repeat(129),
    });
    expect(tooLongReg).toEqual({
      ok: false,
      errors: {
        displayName: "显示名称不超过 40 个字符",
        password: "密码长度不超过 128 位字符",
      },
    });

    const okReg = validateRegisterValues({
      inviteCode: " pilot-inv-2026a ",
      email: " bob@pilot.local ",
      displayName: " Bob Chen ",
      password: "password-123",
    });
    expect(okReg).toEqual({
      ok: true,
      data: {
        inviteCode: "PILOT-INV-2026A",
        email: "bob@pilot.local",
        displayName: "Bob Chen",
        password: "password-123",
      },
    });

    const resolvedOk = await registerFormResolver(
      {
        inviteCode: " pilot-inv-2026a ",
        email: "bob@pilot.local",
        displayName: "Bob",
        password: "password-123",
      },
      undefined,
      { criteriaMode: "firstError", fields: {}, shouldUseNativeValidation: false },
    );
    expect(resolvedOk.errors).toEqual({});
    expect(resolvedOk.values).toMatchObject({ inviteCode: "PILOT-INV-2026A" });
  });

  it("精确映射人机验证错误码与限流重试文案且不丢字段提示", () => {
    const reqErr = extractAuthErrorPresentation(
      new ApiClientError({
        status: 400,
        code: "CAPTCHA_REQUIRED",
        message: "请先完成人机验证后再提交",
        fields: { turnstileToken: "请先完成人机验证" },
      }),
    );
    expect(reqErr.bannerMessage).toBe("请先完成人机验证后再提交");
    expect(reqErr.fields.turnstileToken).toBe("请先完成人机验证");

    const failErr = extractAuthErrorPresentation(
      new ApiClientError({
        status: 400,
        code: "CAPTCHA_FAILED",
        message: "",
      }),
    );
    expect(failErr.bannerMessage).toContain("安全验证未通过");

    const unavailErr = extractAuthErrorPresentation(
      new ApiClientError({
        status: 503,
        code: "CAPTCHA_UNAVAILABLE",
        message: "",
      }),
    );
    expect(unavailErr.bannerMessage).toContain("暂时不可用");
  });
});
