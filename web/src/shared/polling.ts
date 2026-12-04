import { useSyncExternalStore } from "react";

export const POLL_INTERVAL_VALUES = [0, 5, 15, 30] as const;
export type PollIntervalSec = (typeof POLL_INTERVAL_VALUES)[number];

export const DEFAULT_POLL_INTERVAL_SEC: PollIntervalSec = 15;
export const POLL_STORAGE_KEY = "pilot_poll_interval_sec";
const POLL_CHANGE_EVENT = "pilot-poll-interval";

export const POLL_INTERVAL_LABELS: ReadonlyArray<{
  value: PollIntervalSec;
  label: string;
  shortLabel: string;
}> = [
  { value: 0, label: "关闭自动刷新 (0s)", shortLabel: "关闭 (0s)" },
  { value: 5, label: "每 5 秒", shortLabel: "每 5 秒" },
  { value: 15, label: "每 15 秒（默认）", shortLabel: "每 15 秒" },
  { value: 30, label: "每 30 秒", shortLabel: "每 30 秒" },
];

export function parsePollIntervalSec(raw: string | number | null | undefined): PollIntervalSec {
  if (raw === null || raw === undefined || raw === "") {
    return DEFAULT_POLL_INTERVAL_SEC;
  }
  const num = typeof raw === "number" ? raw : Number.parseInt(String(raw), 10);
  if (num === 0 || num === 5 || num === 15 || num === 30) {
    return num;
  }
  return DEFAULT_POLL_INTERVAL_SEC;
}

export function toRefetchInterval(sec: PollIntervalSec): number | false {
  return sec > 0 ? sec * 1000 : false;
}

export function getPollIntervalSec(): PollIntervalSec {
  try {
    const stored = typeof window !== "undefined" ? window.localStorage.getItem(POLL_STORAGE_KEY) : null;
    return parsePollIntervalSec(stored);
  } catch {
    return DEFAULT_POLL_INTERVAL_SEC;
  }
}

export function setPollIntervalSec(next: PollIntervalSec): void {
  if (typeof window === "undefined") return;
  const safe = parsePollIntervalSec(next);
  try {
    window.localStorage.setItem(POLL_STORAGE_KEY, String(safe));
  } catch {
    /* ignore quota / privacy mode write errors */
  }
  window.dispatchEvent(new Event(POLL_CHANGE_EVENT));
}

function subscribePollInterval(onStoreChange: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  const onStorage = (e: StorageEvent) => {
    if (!e.key || e.key === POLL_STORAGE_KEY) {
      onStoreChange();
    }
  };
  window.addEventListener("storage", onStorage);
  window.addEventListener(POLL_CHANGE_EVENT, onStoreChange);
  return () => {
    window.removeEventListener("storage", onStorage);
    window.removeEventListener(POLL_CHANGE_EVENT, onStoreChange);
  };
}

export function usePollInterval(): {
  pollSec: PollIntervalSec;
  refetchInterval: number | false;
  setPollSec: (next: PollIntervalSec) => void;
} {
  const pollSec = useSyncExternalStore(
    subscribePollInterval,
    getPollIntervalSec,
    () => DEFAULT_POLL_INTERVAL_SEC,
  );
  return {
    pollSec,
    refetchInterval: toRefetchInterval(pollSec),
    setPollSec: setPollIntervalSec,
  };
}

/* ---------- 30s 粗粒度共享相对时间时钟（杜绝为“几秒前”开启 1s 整树重绘） ---------- */

const COARSE_CLOCK_INTERVAL_MS = 30_000;
const COARSE_CLOCK_EVENT = "pilot-coarse-clock";

let coarseClientNowMs = Date.now();
let activeClockListeners = 0;
let coarseClockTimerId: number | null = null;

function emitCoarseTick(): void {
  coarseClientNowMs = Date.now();
  if (typeof window !== "undefined") {
    window.dispatchEvent(new Event(COARSE_CLOCK_EVENT));
  }
}

function subscribeCoarseClock(onStoreChange: () => void): () => void {
  if (typeof window === "undefined") return () => {};

  activeClockListeners += 1;
  if (activeClockListeners === 1 && coarseClockTimerId === null) {
    coarseClientNowMs = Date.now();
    coarseClockTimerId = window.setInterval(() => {
      if (typeof document !== "undefined" && document.hidden) {
        return;
      }
      emitCoarseTick();
    }, COARSE_CLOCK_INTERVAL_MS);
  }

  const onVisibilityChange = () => {
    if (typeof document !== "undefined" && !document.hidden) {
      emitCoarseTick();
    }
  };

  window.addEventListener(COARSE_CLOCK_EVENT, onStoreChange);
  document.addEventListener("visibilitychange", onVisibilityChange);

  return () => {
    window.removeEventListener(COARSE_CLOCK_EVENT, onStoreChange);
    document.removeEventListener("visibilitychange", onVisibilityChange);
    activeClockListeners = Math.max(0, activeClockListeners - 1);
    if (activeClockListeners === 0 && coarseClockTimerId !== null) {
      window.clearInterval(coarseClockTimerId);
      coarseClockTimerId = null;
    }
  };
}

export function useCoarseNowMs(): number {
  return useSyncExternalStore(
    subscribeCoarseClock,
    () => coarseClientNowMs,
    () => coarseClientNowMs,
  );
}
