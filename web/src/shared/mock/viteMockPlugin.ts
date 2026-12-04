import type { IncomingMessage, ServerResponse } from "node:http";
import type { Plugin } from "vite";

import { createMockEngine, type MockHttpRequest } from "./mockEngine.ts";

function readRequestBody(req: IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer | string) => {
      chunks.push(typeof chunk === "string" ? Buffer.from(chunk) : chunk);
    });
    req.on("end", () => {
      resolve(Buffer.concat(chunks).toString("utf-8"));
    });
    req.on("error", reject);
  });
}

function flattenHeaders(raw: IncomingMessage["headers"]): Record<string, string | undefined> {
  const out: Record<string, string | undefined> = {};
  for (const [k, v] of Object.entries(raw)) {
    if (Array.isArray(v)) {
      out[k] = k.toLowerCase() === "cookie" ? v.join("; ") : v[0];
    } else {
      out[k] = v;
    }
  }
  return out;
}

export function pilotMockPlugin(adminPath: string): Plugin {
  const cleanAdmin = adminPath.replace(/\/+$/, "") || "/console";
  const apiPrefix = `${cleanAdmin}/api`;
  const engine = createMockEngine({ adminPath: cleanAdmin, autoLoginDefault: true });

  async function middleware(req: IncomingMessage, res: ServerResponse, next: () => void): Promise<void> {
    const rawUrl = req.url ?? "/";
    const pathname = rawUrl.split("?")[0] ?? "/";

    // 开发态访问根路径或不带斜杠的管理端入口时平滑跳转至 {ADMIN_PATH}/
    if (req.method === "GET" && (pathname === "/" || pathname === cleanAdmin)) {
      const qsIndex = rawUrl.indexOf("?");
      const qs = qsIndex >= 0 ? rawUrl.slice(qsIndex) : "";
      res.statusCode = 302;
      res.setHeader("Location", `${cleanAdmin}/${qs}`);
      res.end();
      return;
    }

    const shouldIntercept =
      pathname === "/healthz" ||
      pathname === "/v1" ||
      pathname.startsWith("/v1/") ||
      pathname === apiPrefix ||
      pathname.startsWith(`${apiPrefix}/`);

    if (!shouldIntercept) {
      next();
      return;
    }

    const body =
      req.method === "POST" || req.method === "PUT" || req.method === "PATCH" || req.method === "DELETE"
        ? await readRequestBody(req)
        : undefined;

    const mockReq: MockHttpRequest = {
      method: req.method ?? "GET",
      url: rawUrl,
      headers: flattenHeaders(req.headers),
      body,
    };

    const mockRes = await engine.handleRequest(mockReq);
    res.statusCode = mockRes.status;
    for (const [k, v] of Object.entries(mockRes.headers)) {
      res.setHeader(k, v);
    }

    if (mockRes.isSse && mockRes.sseFrames) {
      res.flushHeaders();
      const isLiveStream = pathname === `${apiPrefix}/admin/live/sse`;

      if (isLiveStream) {
        for (const frame of mockRes.sseFrames) {
          res.write(frame);
        }
        const tickTimer = setInterval(() => {
          if (!res.writableEnded) {
            res.write(engine.buildLiveTickFrame());
          }
        }, 1000);
        const pingTimer = setInterval(() => {
          if (!res.writableEnded) {
            res.write(": ping\n\n");
          }
        }, 15_000);

        req.on("close", () => {
          clearInterval(tickTimer);
          clearInterval(pingTimer);
          if (!res.writableEnded) res.end();
        });
        return;
      }

      // Playground 流式逐帧推送（模拟真实 TTFT 与 token 流）
      let idx = 0;
      const frames = mockRes.sseFrames;
      const pushNext = () => {
        if (res.writableEnded) return;
        const frame = frames[idx];
        if (frame === undefined) {
          res.end();
          return;
        }
        res.write(frame);
        idx += 1;
        setTimeout(pushNext, 35);
      };
      req.on("close", () => {
        if (!res.writableEnded) res.end();
      });
      pushNext();
      return;
    }

    if (mockRes.status === 204) {
      res.end();
      return;
    }

    res.end(mockRes.body);
  }

  return {
    name: "pilot-gate-stateful-mock",
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        middleware(req, res, next).catch(() => {
          if (!res.headersSent) {
            res.statusCode = 500;
            res.setHeader("Content-Type", "application/json; charset=utf-8");
            res.end(
              JSON.stringify({
                error: {
                  code: "INTERNAL_ERROR",
                  message: "开发态有状态 Mock 处理异常",
                  requestId: "req_mock_err",
                },
                serverNowMs: Date.now(),
              }),
            );
          } else if (!res.writableEnded) {
            res.end();
          }
        });
      });
    },
  };
}
