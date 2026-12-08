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

export function subscribeDocumentVisibility(notify: () => void) {
  document.addEventListener("visibilitychange", notify);
  return () => document.removeEventListener("visibilitychange", notify);
}

export function useDocumentVisible() {
  return useSyncExternalStore(
    subscribeDocumentVisibility,
    () => document.visibilityState !== "hidden",
  );
}

const reclaimers: (() => void)[] = [];
let reclaimBound = false;
let hiddenSinceMs = 0;

export function onHiddenReclaim(fn: () => void): void {
  reclaimers.push(fn);
  if (reclaimBound || typeof document === "undefined") return;
  reclaimBound = true;
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") {
      hiddenSinceMs = Date.now();
      return;
    }
    if (hiddenSinceMs > 0 && Date.now() - hiddenSinceMs >= 300_000) {
      hiddenSinceMs = 0;
      for (const reclaim of reclaimers) {
        try {
          reclaim();
        } catch {
          // Keep remaining reclaimers running.
        }
      }
    } else {
      hiddenSinceMs = 0;
    }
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
