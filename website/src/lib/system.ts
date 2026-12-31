import { useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import { THEME_COLORS, type Theme } from "./colors.ts";

/*
  What src/boot.js wrote on <html> before the first paint: theme and system.
  Styles read it straight from there, so most of the page needs no state.
*/

export type { Theme };
export type Platform = "windows" | "linux" | "macos";
export type System = Platform | "other";
/** Some browsers don't tell the processor, among them every one on a Mac that isn't made from Chromium. */
export type Arch = "arm" | "x64" | "unknown";

const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function currentTheme(): Theme {
  return document.documentElement.dataset.theme === "light" ? "light" : "dark";
}

export function useTheme(): Theme {
  return useSyncExternalStore(subscribe, currentTheme, () => "dark");
}

export function setTheme(theme: Theme): void {
  if (theme === currentTheme()) return;
  try {
    localStorage.setItem("theme", theme);
  } catch {
    // Without storage the choice lasts until the page is closed.
  }
  const apply = () =>
    flushSync(() => {
      document.documentElement.dataset.theme = theme;
      document.querySelector('meta[name="theme-color"]')?.setAttribute("content", THEME_COLORS[theme]);
      for (const listener of listeners) listener();
    });
  // One short fade of the whole page. Browsers without it change at once.
  if (document.startViewTransition && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
    document.startViewTransition(apply);
  } else {
    apply();
  }
}

const never = () => () => {};

/** Null in the built page, where nobody is visiting yet. */
export function useSystem(): System | null {
  return useSyncExternalStore(
    never,
    () => document.documentElement.dataset.os as System,
    () => null,
  );
}

/** The browser may take a moment to answer: src/boot.js tells when it does. */
function onArch(listener: () => void): () => void {
  addEventListener("arch", listener);
  return () => removeEventListener("arch", listener);
}

export function useArch(): Arch {
  return useSyncExternalStore(
    onArch,
    () => document.documentElement.dataset.arch as Arch,
    () => "unknown",
  );
}
