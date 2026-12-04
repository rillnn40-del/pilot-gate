import { describe, expect, it } from "vitest";

import {
  loginFormSchema,
  normalizeInviteCode,
  registerFormSchema,
} from "./authSchemas";

describe("authSchemas.ts — 登录与邀请码开户表单 Zod 校验与规范化", () => {
  it("登录与邀请码注册表单 Zod Schema 校验与邀请码大写规范化准确", () => {
    expect(normalizeInviteCode("  pilot-inv-2026a ")).toBe("PILOT-INV-2026A");
    expect(loginFormSchema.safeParse({ email: "bad", password: "" }).success).toBe(false);
    expect(
      loginFormSchema.safeParse({ email: "admin@pilot.local", password: "pilot-admin-123" }).success,
    ).toBe(true);

    const regParsed = registerFormSchema.safeParse({
      inviteCode: " pilot-inv-2026a ",
      email: "bob@pilot.local",
      displayName: "Bob",
      password: "password-123",
    });
    expect(regParsed.success).toBe(true);
    if (regParsed.success) {
      expect(regParsed.data.inviteCode).toBe("PILOT-INV-2026A");
    }
  });
});
