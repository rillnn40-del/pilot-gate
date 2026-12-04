import { describe, expect, it } from "vitest";

import type { LiveEventDto, LiveTrafficBucketDto } from "@/shared/types";

import {
  appendToLiveRingBuffer,
  computeReconnectDelayMs,
  computeScrollTopCompensation,
  consumeLiveSseBuffer,
  decodeLiveSseFrame,
  isScrolledNearBottom,
  LIVE_BUCKET_WINDOW_SIZE,
  LIVE_EVENT_ROW_HEIGHT_PX,
  LIVE_RING_BUFFER_CAPACITY,
  LIVE_WATCHDOG_TIMEOUT_MS,
  mergeLiveBuckets,
  summarizeLiveWindow,
} from "./liveModel";

function makeBucket(
  secondEpoch: number,
  overrides?: Partial<LiveTrafficBucketDto>,
): LiveTrafficBucketDto {
  return {
    secondEpoch,
    label: overrides?.label ?? `12:00:${String(secondEpoch % 60).padStart(2, "0")}`,
    requests: overrides?.requests ?? 4,
    errors: overrides?.errors ?? 0,
    tokens: overrides?.tokens ?? 800,
  };
}

function makeLiveEvent(index: number, createdAtMs = 1_764_842_400_000 + index * 100): LiveEventDto {
  return {
    id: `ulg_live_${index}`,
    requestId: `req_live_${index}`,
    model: index % 2 === 0 ? "gpt-4o-mini" : "claude-3-7-sonnet",
    virtualKeyMask: "sk-pilot-7f...9c1d",
    channelName: "OpenAI US-East 主力池",
    statusCode: index % 10 === 0 ? 502 : 200,
    durationMs: 320 + (index % 5) * 40,
    costNanoUsd: 120_000,
    createdAtMs,
  };
}

describe("liveModel pure stream & ring-buffer logic", () => {
  it("locks heartbeat watchdog timeout to 2.5x 15s = 37,500ms", () => {
    expect(LIVE_WATCHDOG_TIMEOUT_MS).toBe(37_500);
    expect(LIVE_RING_BUFFER_CAPACITY).toBe(2_000);
    expect(LIVE_BUCKET_WINDOW_SIZE).toBe(30);
  });

  describe("incremental SSE frame parser", () => {
    it("parses chunked ping comments, meta, tick, request, and done frames while keeping incomplete tail", () => {
      const chunk1 = ": ping\n\nevent: meta\ndata: {\"serverNowMs\":1000,\"buckets\":[],\"recent";
      const res1 = consumeLiveSseBuffer(chunk1);

      expect(res1.frames).toEqual([{ kind: "comment", comment: "ping" }]);
      expect(decodeLiveSseFrame(res1.frames[0]!)).toEqual({ type: "heartbeat" });
      expect(res1.rest).toBe("event: meta\ndata: {\"serverNowMs\":1000,\"buckets\":[],\"recent");

      const chunk2 =
        res1.rest +
        "Events\":[]}\r\n\r\nevent: tick\r\ndata: {\"serverNowMs\":2000,\"bucket\":{\"secondEpoch\":2,\"label\":\"00:00:02\",\"requests\":5,\"errors\":1,\"tokens\":900}}\r\n\r\nevent: done\ndata: {}\n\n";
      const res2 = consumeLiveSseBuffer(chunk2);

      expect(res2.rest).toBe("");
      expect(res2.frames).toHaveLength(3);

      const metaMsg = decodeLiveSseFrame(res2.frames[0]!);
      expect(metaMsg).toEqual({
        type: "meta",
        payload: { serverNowMs: 1000, buckets: [], recentEvents: [] },
      });

      const tickMsg = decodeLiveSseFrame(res2.frames[1]!);
      expect(tickMsg?.type).toBe("tick");

      const doneMsg = decodeLiveSseFrame(res2.frames[2]!);
      expect(doneMsg).toEqual({ type: "done" });
    });

    it("ignores malformed JSON frames safely without throwing", () => {
      const { frames } = consumeLiveSseBuffer("event: tick\ndata: {broken-json\n\n");
      expect(frames).toHaveLength(1);
      expect(decodeLiveSseFrame(frames[0]!)).toBeNull();
    });
  });

  describe("1Hz 30-second sliding bucket merger", () => {
    it("slides a continuous 30-second window, fills missing gap seconds with 0, and updates in-place ticks", () => {
      const initial = Array.from({ length: 30 }, (_, idx) =>
        makeBucket(100 + idx, { requests: idx + 1, tokens: (idx + 1) * 100 }),
      );

      // Update same second 129 in-place
      const updatedSameSec = mergeLiveBuckets(
        initial,
        makeBucket(129, { requests: 42, errors: 2, tokens: 9_600 }),
      );
      expect(updatedSameSec).toHaveLength(30);
      expect(updatedSameSec[0]?.secondEpoch).toBe(100);
      expect(updatedSameSec[29]).toMatchObject({
        secondEpoch: 129,
        requests: 42,
        errors: 2,
        tokens: 9_600,
      });

      // Advance by 3 seconds (130, 131 missing -> zero-filled; 132 has traffic)
      const slid = mergeLiveBuckets(
        updatedSameSec,
        makeBucket(132, { requests: 7, errors: 0, tokens: 1_400 }),
      );
      expect(slid).toHaveLength(30);
      expect(slid[0]?.secondEpoch).toBe(103);
      expect(slid[27]).toMatchObject({ secondEpoch: 130, requests: 0, errors: 0, tokens: 0 });
      expect(slid[28]).toMatchObject({ secondEpoch: 131, requests: 0, errors: 0, tokens: 0 });
      expect(slid[29]).toMatchObject({ secondEpoch: 132, requests: 7, errors: 0, tokens: 1_400 });
    });

    it("summarizes 30s window metrics without NaN when empty or all zero", () => {
      const emptySummary = summarizeLiveWindow([]);
      expect(emptySummary).toEqual({
        totalRequests: 0,
        totalErrors: 0,
        totalTokens: 0,
        peakRps: 0,
        peakTokensPerSec: 0,
        latestRps: 0,
        latestTokensPerSec: 0,
        errorRatePercent: 0,
      });
      expect(Number.isNaN(emptySummary.errorRatePercent)).toBe(false);
    });
  });

  describe("2,000-row ring buffer, monotonic keys, and scrollTop compensation", () => {
    it("assigns strictly monotonic seqKeys, deduplicates replayed IDs, and caps at 2,000 rows dropping oldest head items", () => {
      const firstBatch = Array.from({ length: 1_990 }, (_, i) => makeLiveEvent(i + 1));
      const step1 = appendToLiveRingBuffer({
        current: [],
        incoming: firstBatch,
        nextSeq: 1,
      });

      expect(step1.entries).toHaveLength(1_990);
      expect(step1.droppedCount).toBe(0);
      expect(step1.nextSeq).toBe(1_991);
      expect(step1.entries[0]?.seqKey).toBe("live_seq_1");
      expect(step1.entries[1_989]?.seqKey).toBe("live_seq_1990");

      // Replay 5 duplicate IDs + append 35 brand-new events -> 1990 + 35 = 2025 -> drops 25 oldest rows
      const secondBatch = [
        makeLiveEvent(1_986),
        makeLiveEvent(1_990),
        ...Array.from({ length: 35 }, (_, i) => makeLiveEvent(1_991 + i)),
      ];
      const step2 = appendToLiveRingBuffer({
        current: step1.entries,
        incoming: secondBatch,
        nextSeq: step1.nextSeq,
      });

      expect(step2.entries).toHaveLength(2_000);
      expect(step2.appendedCount).toBe(35);
      expect(step2.droppedCount).toBe(25);
      expect(step2.entries[0]?.event.id).toBe("ulg_live_26");
      expect(step2.entries[0]?.seqKey).toBe("live_seq_26");
      expect(step2.entries[1_999]?.event.id).toBe("ulg_live_2025");
      expect(step2.entries[1_999]?.seqKey).toBe("live_seq_2025");
    });

    it("computes sticky bottom threshold (<= 24px) and exact scrollTop compensation on head eviction", () => {
      // Distance to bottom = 1000 - 676 - 300 = 24 -> sticky!
      expect(isScrolledNearBottom(676, 300, 1_000)).toBe(true);
      // Distance to bottom = 1000 - 675 - 300 = 25 -> user scrolled up!
      expect(isScrolledNearBottom(675, 300, 1_000)).toBe(false);

      // User is reading at scrollTop = 3200px while 25 rows (25 * 40px = 1000px) are dropped from head
      const compensated = computeScrollTopCompensation({
        prevScrollTop: 3_200,
        droppedCount: 25,
        rowHeightPx: LIVE_EVENT_ROW_HEIGHT_PX,
      });
      expect(compensated).toBe(3_200 - 25 * LIVE_EVENT_ROW_HEIGHT_PX);

      // Clamps at 0 if dropped height exceeds prevScrollTop
      expect(
        computeScrollTopCompensation({
          prevScrollTop: 80,
          droppedCount: 5,
          rowHeightPx: 40,
        }),
      ).toBe(0);
    });

    it("computes bounded exponential reconnect backoff", () => {
      expect(computeReconnectDelayMs(0)).toBe(1_000);
      expect(computeReconnectDelayMs(1)).toBe(2_000);
      expect(computeReconnectDelayMs(2)).toBe(4_000);
      expect(computeReconnectDelayMs(10)).toBe(15_000);
    });
  });
});
