import { vi } from "vitest";

/**
 * jsdom has no `matchMedia`. Install one whose `matches` answers from
 * `match(query)`, and let a test change the viewport and notify the
 * listeners the app registered (as a real resize would).
 */
export function stubMatchMedia(
  match: (query: string) => boolean = () => false,
) {
  let current = match;
  const listeners = new Set<() => void>();
  vi.stubGlobal("matchMedia", (query: string) => ({
    get matches() {
      return current(query);
    },
    media: query,
    onchange: null,
    addEventListener: (_type: string, listener: () => void) =>
      listeners.add(listener),
    removeEventListener: (_type: string, listener: () => void) =>
      listeners.delete(listener),
    addListener: (listener: () => void) => listeners.add(listener),
    removeListener: (listener: () => void) => listeners.delete(listener),
    dispatchEvent: () => false,
  }));
  return {
    set(next: (query: string) => boolean) {
      current = next;
      listeners.forEach((listener) => listener());
    },
  };
}

/** The compact Workbench breakpoint (`COMPACT_WORKBENCH_QUERY`). */
export const compactQuery = (compact: boolean) => (query: string) =>
  compact && query === "(max-width: 760px)";

/**
 * The OS the WebView reports through `navigator.platform` (jsdom reports
 * none). Pass `"MacIntel"` for a Mac; restore with the returned function.
 */
export function stubPlatform(platform: string) {
  Object.defineProperty(navigator, "platform", {
    configurable: true,
    get: () => platform,
  });
  return () => {
    Reflect.deleteProperty(navigator, "platform");
  };
}
