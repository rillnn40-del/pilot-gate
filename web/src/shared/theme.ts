import { useSyncExternalStore } from "react";

export type ThemeMode = "system" | "light" | "dark";
export type ResolvedTheme = "light" | "dark";

const STORAGE_KEY = "app_theme";
const THEME_EVT = "app-theme";
const DARK_MQ = "(prefers-color-scheme: dark)";

const readMode = (): ThemeMode => {
  try {
    const s = typeof window !== "undefined" ? localStorage.getItem(STORAGE_KEY) : null;
    return s === "light" || s === "dark" ? s : "system";
  } catch {
    return "system";
  }
};

const resolve = (m: ThemeMode): ResolvedTheme =>
  m === "dark" || (m === "system" && typeof window !== "undefined" && Boolean(window.matchMedia?.(DARK_MQ).matches))
    ? "dark"
    : "light";

const getSnapshot = (): string => {
  const m = readMode();
  return `${m}:${resolve(m)}`;
};

export function applyTheme(): void {
  if (typeof document === "undefined") return;
  const next = resolve(readMode());
  const root = document.documentElement;
  root.classList.toggle("dark", next === "dark");
  root.style.colorScheme = next;
}

export function setThemeMode(mode: ThemeMode): void {
  if (typeof window === "undefined") return;
  try {
    localStorage.setItem(STORAGE_KEY, mode);
  } catch {
    /* ignore storage write errors */
  }
  applyTheme();
  window.dispatchEvent(new Event(THEME_EVT));
}

function subscribe(cb: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  const sync = () => {
    applyTheme();
    cb();
  };
  const mql = window.matchMedia?.(DARK_MQ);
  const onStorage = (e: StorageEvent) => {
    if (!e.key || e.key === STORAGE_KEY) sync();
  };
  mql?.addEventListener("change", sync);
  window.addEventListener("storage", onStorage);
  window.addEventListener(THEME_EVT, cb);
  return () => {
    mql?.removeEventListener("change", sync);
    window.removeEventListener("storage", onStorage);
    window.removeEventListener(THEME_EVT, cb);
  };
}

export function useTheme(): { mode: ThemeMode; resolved: ResolvedTheme; setMode: (mode: ThemeMode) => void } {
  const snapshot = useSyncExternalStore(subscribe, getSnapshot, () => "system:light");
  const [rawMode, rawResolved] = snapshot.split(":");
  const mode: ThemeMode = rawMode === "light" || rawMode === "dark" ? rawMode : "system";
  const resolved: ResolvedTheme = rawResolved === "dark" ? "dark" : "light";
  return { mode, resolved, setMode: setThemeMode };
}
