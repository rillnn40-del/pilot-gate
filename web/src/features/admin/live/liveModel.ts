import type {
  LiveEventDto,
  LiveMetaEvent,
  LiveTickEvent,
  LiveTrafficBucketDto,
} from "@/shared/types";

export const LIVE_HEARTBEAT_MS = 15_000;
export const LIVE_WATCHDOG_TIMEOUT_MS = 37_500; // 2.5 × 15000ms
export const LIVE_BUCKET_WINDOW_SIZE = 30;
export const LIVE_RING_BUFFER_CAPACITY = 2_000;
export const LIVE_STICKY_BOTTOM_THRESHOLD_PX = 24;
export const LIVE_EVENT_ROW_HEIGHT_PX = 40;

export type LiveConnectionStatus =
  | "connecting"
  | "live"
  | "reconnecting"
  | "paused"
  | "closed"
  | "error";

export type RawLiveSseFrame =
  | { kind: "comment"; comment: string }
  | { kind: "event"; event: string; data: string };

export type DecodedLiveMessage =
  | { type: "heartbeat" }
  | { type: "done" }
  | { type: "meta"; payload: LiveMetaEvent }
  | { type: "tick"; payload: LiveTickEvent }
  | {
      type: "request";
      payload: {
        serverNowMs?: number;
        event: LiveEventDto;
        bucket?: LiveTrafficBucketDto;
      };
    };

export interface LiveStreamEntry {
  /** 入队时单调递增生成的唯一键，严禁使用数组下标作为 React key。 */
  seqKey: string;
  seq: number;
  event: LiveEventDto;
}

export interface LiveWindowSummary {
  totalRequests: number;
  totalErrors: number;
  totalTokens: number;
  peakRps: number;
  peakTokensPerSec: number;
  latestRps: number;
  latestTokensPerSec: number;
  errorRatePercent: number;
}

function isRecord(val: unknown): val is Record<string, unknown> {
  return typeof val === "object" && val !== null;
}

function toSafeNonNegInt(val: unknown): number {
  return typeof val === "number" && Number.isFinite(val) && val > 0 ? Math.trunc(val) : 0;
}

export function formatSecondEpochHms(secondEpoch: number): string {
  const safeSec = Number.isFinite(secondEpoch) ? Math.trunc(secondEpoch) : 0;
  const date = new Date(safeSec * 1000);
  if (Number.isNaN(date.getTime())) return "00:00:00";
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

function sanitizeBucket(raw: LiveTrafficBucketDto): LiveTrafficBucketDto {
  const sec = Number.isFinite(raw.secondEpoch) ? Math.trunc(raw.secondEpoch) : 0;
  return {
    secondEpoch: sec,
    label: typeof raw.label === "string" && raw.label.length > 0 ? raw.label : formatSecondEpochHms(sec),
    requests: toSafeNonNegInt(raw.requests),
    errors: toSafeNonNegInt(raw.errors),
    tokens: toSafeNonNegInt(raw.tokens),
  };
}

function isLiveEventDtoLike(val: unknown): val is LiveEventDto {
  return (
    isRecord(val) &&
    typeof val["id"] === "string" &&
    typeof val["requestId"] === "string" &&
    typeof val["model"] === "string" &&
    typeof val["statusCode"] === "number"
  );
}

function isLiveBucketDtoLike(val: unknown): val is LiveTrafficBucketDto {
  return isRecord(val) && typeof val["secondEpoch"] === "number";
}

/**
 * 增量式 SSE 分帧解析器：
 * - 完整保留 `: ping` 等注释心跳帧供重置 37.5s 看门狗；
 * - 兼容 `\r\n` 与跨 TCP 分片拆包，尾部未闭合帧保留在 `rest` 等待下一块拼接。
 */
export function consumeLiveSseBuffer(rawBuffer: string): {
  frames: RawLiveSseFrame[];
  rest: string;
} {
  if (rawBuffer.length === 0) {
    return { frames: [], rest: "" };
  }

  let carryCr = "";
  let working = rawBuffer;
  if (working.endsWith("\r")) {
    carryCr = "\r";
    working = working.slice(0, -1);
  }

  const normalized = working.replace(/\r\n/g, "\n");
  const blocks = normalized.split("\n\n");
  const incomplete = (blocks.pop() ?? "") + carryCr;

  const frames: RawLiveSseFrame[] = [];

  for (const block of blocks) {
    const rawLines = block.split("\n").filter((line) => line.length > 0);
    if (rawLines.length === 0) continue;

    const commentLines: string[] = [];
    const dataLines: string[] = [];
    let eventName = "message";
    let hasEventOrData = false;

    for (const line of rawLines) {
      if (line.startsWith(":")) {
        commentLines.push(line.slice(1).trim());
      } else if (line.startsWith("event:")) {
        hasEventOrData = true;
        eventName = line.slice(6).trim() || "message";
      } else if (line.startsWith("data:")) {
        hasEventOrData = true;
        const rawData = line.slice(5);
        dataLines.push(rawData.startsWith(" ") ? rawData.slice(1) : rawData);
      }
    }

    if (!hasEventOrData && commentLines.length > 0) {
      frames.push({ kind: "comment", comment: commentLines.join("\n") });
      continue;
    }

    if (hasEventOrData) {
      frames.push({
        kind: "event",
        event: eventName,
        data: dataLines.join("\n"),
      });
    }
  }

  return { frames, rest: incomplete };
}

/**
 * 安全解码单帧 SSE 消息（损坏 JSON 安全丢弃返回 null，绝不抛异常炸断流）。
 */
export function decodeLiveSseFrame(frame: RawLiveSseFrame): DecodedLiveMessage | null {
  if (frame.kind === "comment") {
    return { type: "heartbeat" };
  }

  if (frame.event === "done") {
    return { type: "done" };
  }

  if (!frame.data) {
    return null;
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(frame.data) as unknown;
  } catch {
    return null;
  }

  if (!isRecord(parsed)) {
    return null;
  }

  if (frame.event === "meta") {
    const serverNowMs =
      typeof parsed["serverNowMs"] === "number" && Number.isFinite(parsed["serverNowMs"])
        ? parsed["serverNowMs"]
        : Date.now();
    const rawBuckets = Array.isArray(parsed["buckets"]) ? parsed["buckets"] : [];
    const rawEvents = Array.isArray(parsed["recentEvents"]) ? parsed["recentEvents"] : [];
    return {
      type: "meta",
      payload: {
        serverNowMs,
        buckets: rawBuckets.filter(isLiveBucketDtoLike).map(sanitizeBucket),
        recentEvents: rawEvents.filter(isLiveEventDtoLike),
      },
    };
  }

  if (frame.event === "tick") {
    if (!isLiveBucketDtoLike(parsed["bucket"])) {
      return null;
    }
    const serverNowMs =
      typeof parsed["serverNowMs"] === "number" && Number.isFinite(parsed["serverNowMs"])
        ? parsed["serverNowMs"]
        : Date.now();
    const latestEvent = isLiveEventDtoLike(parsed["latestEvent"])
      ? parsed["latestEvent"]
      : undefined;
    return {
      type: "tick",
      payload: {
        serverNowMs,
        bucket: sanitizeBucket(parsed["bucket"]),
        ...(latestEvent ? { latestEvent } : {}),
      },
    };
  }

  if (frame.event === "request") {
    const directEvent = isLiveEventDtoLike(parsed)
      ? parsed
      : isLiveEventDtoLike(parsed["event"])
        ? parsed["event"]
        : null;
    if (!directEvent) {
      return null;
    }
    const serverNowMs =
      typeof parsed["serverNowMs"] === "number" && Number.isFinite(parsed["serverNowMs"])
        ? parsed["serverNowMs"]
        : undefined;
    const bucket = isLiveBucketDtoLike(parsed["bucket"])
      ? sanitizeBucket(parsed["bucket"])
      : undefined;
    return {
      type: "request",
      payload: {
        ...(serverNowMs !== undefined ? { serverNowMs } : {}),
        event: directEvent,
        ...(bucket ? { bucket } : {}),
      },
    };
  }

  return null;
}

/**
 * 1Hz 30 秒滑动窗口合并：
 * - 同秒重复到达原地覆盖更新；
 * - 新秒推进时自动补齐中间空缺秒为 0 值桶，保持严格连续的最近 30 秒序列。
 */
export function mergeLiveBuckets(
  current: readonly LiveTrafficBucketDto[],
  incoming: LiveTrafficBucketDto | readonly LiveTrafficBucketDto[],
  windowSize: number = LIVE_BUCKET_WINDOW_SIZE,
): LiveTrafficBucketDto[] {
  const safeWindow = Math.max(1, Math.trunc(windowSize));
  const incomingList = Array.isArray(incoming)
    ? incoming
    : [incoming as LiveTrafficBucketDto];

  const bySecond = new Map<number, LiveTrafficBucketDto>();
  let latestSec = Number.NEGATIVE_INFINITY;

  for (const item of current) {
    const clean = sanitizeBucket(item);
    if (clean.secondEpoch > 0) {
      bySecond.set(clean.secondEpoch, clean);
      if (clean.secondEpoch > latestSec) latestSec = clean.secondEpoch;
    }
  }

  for (const item of incomingList) {
    const clean = sanitizeBucket(item);
    if (clean.secondEpoch > 0) {
      bySecond.set(clean.secondEpoch, clean);
      if (clean.secondEpoch > latestSec) latestSec = clean.secondEpoch;
    }
  }

  if (!Number.isFinite(latestSec) || latestSec <= 0) {
    return [];
  }

  const startSec = latestSec - (safeWindow - 1);
  const windowBuckets: LiveTrafficBucketDto[] = [];

  for (let sec = startSec; sec <= latestSec; sec += 1) {
    const hit = bySecond.get(sec);
    if (hit) {
      windowBuckets.push(hit);
    } else {
      windowBuckets.push({
        secondEpoch: sec,
        label: formatSecondEpochHms(sec),
        requests: 0,
        errors: 0,
        tokens: 0,
      });
    }
  }

  return windowBuckets;
}

/**
 * 2,000 行环形缓冲追加（最旧在顶 index 0、最新在底）：
 * - 按 event.id 去重（防止断线重连 meta 重放重复行）；
 * - 每条新记录分配单调唯一 seqKey（如 "live_seq_1"）；
 * - 超过 2,000 条时从头部裁掉最旧 droppedCount 行，供 useLayoutEffect 执行 scrollTop 像素补偿。
 */
export function appendToLiveRingBuffer(params: {
  current: readonly LiveStreamEntry[];
  incoming: readonly LiveEventDto[];
  nextSeq: number;
  capacity?: number;
  sortIncomingChronological?: boolean;
}): {
  entries: LiveStreamEntry[];
  appendedCount: number;
  droppedCount: number;
  nextSeq: number;
} {
  const { current, incoming, sortIncomingChronological = false } = params;
  const capacity = Math.max(1, Math.trunc(params.capacity ?? LIVE_RING_BUFFER_CAPACITY));
  let seqCursor = Math.max(1, Math.trunc(params.nextSeq));

  if (incoming.length === 0) {
    return {
      entries: [...current],
      appendedCount: 0,
      droppedCount: 0,
      nextSeq: seqCursor,
    };
  }

  const seenIds = new Set<string>();
  for (const entry of current) {
    seenIds.add(entry.event.id);
  }

  const unseen: LiveEventDto[] = [];
  for (const evt of incoming) {
    if (!seenIds.has(evt.id)) {
      seenIds.add(evt.id);
      unseen.push(evt);
    }
  }

  if (unseen.length === 0) {
    return {
      entries: [...current],
      appendedCount: 0,
      droppedCount: 0,
      nextSeq: seqCursor,
    };
  }

  if (sortIncomingChronological) {
    unseen.sort((a, b) =>
      a.createdAtMs !== b.createdAtMs ? a.createdAtMs - b.createdAtMs : a.id.localeCompare(b.id),
    );
  }

  const appended: LiveStreamEntry[] = unseen.map((event) => {
    const seq = seqCursor;
    seqCursor += 1;
    return {
      seqKey: `live_seq_${seq}`,
      seq,
      event,
    };
  });

  const combined = [...current, ...appended];
  if (combined.length <= capacity) {
    return {
      entries: combined,
      appendedCount: appended.length,
      droppedCount: 0,
      nextSeq: seqCursor,
    };
  }

  const droppedCount = combined.length - capacity;
  return {
    entries: combined.slice(droppedCount),
    appendedCount: appended.length,
    droppedCount,
    nextSeq: seqCursor,
  };
}

export function isScrolledNearBottom(
  scrollTop: number,
  clientHeight: number,
  scrollHeight: number,
  thresholdPx: number = LIVE_STICKY_BOTTOM_THRESHOLD_PX,
): boolean {
  if (
    !Number.isFinite(scrollTop) ||
    !Number.isFinite(clientHeight) ||
    !Number.isFinite(scrollHeight)
  ) {
    return true;
  }
  return scrollHeight - scrollTop - clientHeight <= thresholdPx;
}

export function computeScrollTopCompensation(params: {
  prevScrollTop: number;
  droppedCount: number;
  rowHeightPx?: number;
  measuredDroppedHeightPx?: number;
}): number {
  const safePrev = Number.isFinite(params.prevScrollTop) ? params.prevScrollTop : 0;
  const safeDropped = Math.max(0, Math.trunc(params.droppedCount));
  if (safeDropped === 0) {
    return Math.max(0, Math.round(safePrev));
  }
  const unitHeight = params.rowHeightPx ?? LIVE_EVENT_ROW_HEIGHT_PX;
  const delta =
    typeof params.measuredDroppedHeightPx === "number" &&
    Number.isFinite(params.measuredDroppedHeightPx)
      ? params.measuredDroppedHeightPx
      : safeDropped * unitHeight;

  return Math.max(0, Math.round(safePrev - delta));
}

export function summarizeLiveWindow(
  buckets: readonly LiveTrafficBucketDto[],
): LiveWindowSummary {
  let totalRequests = 0;
  let totalErrors = 0;
  let totalTokens = 0;
  let peakRps = 0;
  let peakTokensPerSec = 0;

  for (const b of buckets) {
    const req = toSafeNonNegInt(b.requests);
    const err = toSafeNonNegInt(b.errors);
    const tok = toSafeNonNegInt(b.tokens);
    totalRequests += req;
    totalErrors += err;
    totalTokens += tok;
    if (req > peakRps) peakRps = req;
    if (tok > peakTokensPerSec) peakTokensPerSec = tok;
  }

  const latest = buckets[buckets.length - 1];
  const latestRps = latest ? toSafeNonNegInt(latest.requests) : 0;
  const latestTokensPerSec = latest ? toSafeNonNegInt(latest.tokens) : 0;
  const errorRatePercent =
    totalRequests > 0 ? Number(((totalErrors / totalRequests) * 100).toFixed(1)) : 0;

  return {
    totalRequests,
    totalErrors,
    totalTokens,
    peakRps,
    peakTokensPerSec,
    latestRps,
    latestTokensPerSec,
    errorRatePercent,
  };
}

export function computeReconnectDelayMs(attempt: number): number {
  const safeAttempt = Math.max(0, Math.min(10, Math.trunc(attempt)));
  return Math.min(15_000, 1_000 * 2 ** safeAttempt);
}
