import path from "node:path";
import { fileURLToPath } from "node:url";

import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

import { pilotMockPlugin } from "./src/shared/mock/viteMockPlugin.ts";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ADMIN_PATH = (process.env.ADMIN_PATH || "/console").replace(/\/+$/, "") || "/console";
const BACKEND_TARGET = process.env.BACKEND_TARGET || "http://127.0.0.1:3000";

export default defineConfig(({ command, mode }) => {
  const enableMock = command === "serve" && (mode === "mock" || process.env.MOCK !== "0");

  return {
    base: command === "serve" ? `${ADMIN_PATH}/` : "./",
    html: {
      cspNonce: "__CSP_NONCE__",
    },
    plugins: [
      tailwindcss(),
      react(),
      ...(enableMock ? [pilotMockPlugin(ADMIN_PATH)] : []),
    ],
    resolve: {
      alias: {
        "@": path.resolve(__dirname, "./src"),
      },
    },
    build: {
      outDir: "dist",
      emptyOutDir: true,
      sourcemap: false,
      rolldownOptions: {
        output: {
          inlineDynamicImports: true,
        },
      },
    },
    test: {
      include: ["src/**/*.{test,spec}.{ts,tsx}"],
    },
    server: {
      host: "127.0.0.1",
      proxy: enableMock
        ? undefined
        : {
            [`${ADMIN_PATH}/api`]: {
              target: BACKEND_TARGET,
              changeOrigin: false,
            },
            "/v1": {
              target: BACKEND_TARGET,
              changeOrigin: false,
            },
            "/healthz": {
              target: BACKEND_TARGET,
              changeOrigin: false,
            },
          },
    },
  };
});
