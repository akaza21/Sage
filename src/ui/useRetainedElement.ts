import { useCallback, useEffect, useState, useSyncExternalStore } from "react";

/** A callback-ref element that survives Activity hiding, which detaches refs but keeps the DOM node connected. */
export function useRetainedElement<T extends Element>() {
  const [element, setElement] = useState<T | null>(null);
  const ref = useCallback((next: T | null) => {
    if (next) {
      setElement(next);
      return;
    }
    queueMicrotask(() =>
      setElement((current) => (current?.isConnected ? current : null)),
    );
  }, []);
  return [element, ref] as const;
}

const TEXT_FIELD = "input, textarea, select, [contenteditable=true]";

/**
 * A read-only editor stays focusable (and contenteditable) so the keyboard can
 * reach it, but it edits nothing, so shared keys such as Escape go to its
 * container.
 */
export function isEditableTextTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  const field = target.closest(TEXT_FIELD);
  return (
    field !== null &&
    field.getAttribute("aria-readonly") !== "true" &&
    !(field instanceof HTMLInputElement && field.readOnly) &&
    !(field instanceof HTMLTextAreaElement && field.readOnly)
  );
}

/**
 * Hidden Activity trees keep their state and DOM until wake, so anything
 * holding a secret clears itself here. `clear` must be stable, or it also runs
 * on every change of identity.
 */
export function useClearOnSuspend(clear: () => void) {
  useEffect(() => clear, [clear]);
}

function subscribe(notify: () => void) {
  document.addEventListener("visibilitychange", notify);
  return () => document.removeEventListener("visibilitychange", notify);
}

export function useDocumentVisible() {
  return useSyncExternalStore(
    subscribe,
    () => document.visibilityState !== "hidden",
  );
}

const reclaimers: (() => void)[] = [];
export const onHiddenReclaim = (fn: () => void) => reclaimers.push(fn);

let bound = false;
export function bindWindowBlurPause(): void {
  if (bound) return;
  bound = true;
  let b: ReturnType<typeof setTimeout> | undefined;
  let h: ReturnType<typeof setTimeout> | undefined;
  const ds = document.documentElement.dataset;
  addEventListener("focus", () => {
    clearTimeout(b);
    delete ds.windowBlurred;
  });
  addEventListener("blur", () => {
    clearTimeout(b);
    b = setTimeout(() => (ds.windowBlurred = "true"), 3_000);
  });
  document.addEventListener("visibilitychange", () => {
    clearTimeout(h);
    if (document.visibilityState === "hidden")
      h = setTimeout(() => reclaimers.forEach((f) => f()), 60_000);
  });
}

/**
 * WebKit (the macOS and Linux webview) has no requestIdleCallback, so there the
 * preload waits this long instead of running during startup.
 */
const IDLE_PRELOAD_TIMEOUT_MS = 2000;

export function whenIdle(run: () => void): () => void {
  if (typeof window.requestIdleCallback === "function") {
    const handle = window.requestIdleCallback(run, {
      timeout: IDLE_PRELOAD_TIMEOUT_MS,
    });
    return () => window.cancelIdleCallback(handle);
  }
  const timer = window.setTimeout(run, IDLE_PRELOAD_TIMEOUT_MS);
  return () => window.clearTimeout(timer);
}
