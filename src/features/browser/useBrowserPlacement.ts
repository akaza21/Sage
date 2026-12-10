import { useEffect, useRef, useState, type RefObject } from "react";
import {
  isNativePageDragCovered,
  nativePageOverlapped,
  subscribeNativePageLayers,
} from "../../ui/nativePageLayers";
import { subscribeWorkbenchWindowMode } from "../../shared/state/workbenchWindowMode";
import { browserErrorMessage } from "./browserTabEvents";
import {
  coverBrowser,
  hideBrowser,
  positionBrowser,
} from "../../ports/nativeBrowserPort";

const COVER_SNAPSHOT_RE = /^data:image\/(jpeg|png);base64,[A-Za-z0-9+/=]+$/;
const MAX_CACHED_COVER_SNAPSHOTS = 4;
const pendingHide = new Map<string, Promise<unknown>>();
const lastCoverSnapshots = new Map<string, string>();

function rememberCoverSnapshot(tabId: string, snapshot: string) {
  if (lastCoverSnapshots.has(tabId)) lastCoverSnapshots.delete(tabId);
  lastCoverSnapshots.set(tabId, snapshot);
  while (lastCoverSnapshots.size > MAX_CACHED_COVER_SNAPSHOTS) {
    const oldest = lastCoverSnapshots.keys().next().value;
    if (oldest === undefined) break;
    lastCoverSnapshots.delete(oldest);
  }
}

function trackHide<T>(tabId: string, run: () => Promise<T>): Promise<T> {
  const next = afterPendingHide(tabId, run);
  const tail = next.then(
    () => undefined,
    () => undefined,
  );
  pendingHide.set(tabId, tail);
  void tail.finally(() => {
    if (pendingHide.get(tabId) === tail) pendingHide.delete(tabId);
  });
  return next;
}

function afterPendingHide<T>(tabId: string, run: () => Promise<T>): Promise<T> {
  const prev = pendingHide.get(tabId);
  return prev ? prev.catch(() => undefined).then(run) : run();
}

export function useBrowserPlacement(
  tabId: string,
  frame: RefObject<HTMLDivElement | null>,
  surface: RefObject<HTMLElement | null>,
  onError: (message: string | null) => void,
  hidden = false,
  liveSnapshotRef?: RefObject<((snapshot: string) => void) | null>,
): string | null {
  const [coverSnapshot, setCoverSnapshot] = useState<[string, string] | null>(
    () => {
      const remembered = lastCoverSnapshots.get(tabId);
      return remembered ? [tabId, remembered] : null;
    },
  );
  // A page that replaces the browser for a while (History) hides it for
  // real, ending Annotate, as a tab switch does.
  const hiddenRef = useRef(hidden);
  const placeRef = useRef<() => void>(() => undefined);
  useEffect(() => {
    hiddenRef.current = hidden;
    placeRef.current();
  }, [hidden]);
  useEffect(() => {
    const element = frame.current;
    if (!element) return;
    const center = element.closest(".center-region");
    const agentCanvas = element.closest(".agent-artifact-pane__canvas");
    const motionHost =
      element.closest(".agent-artifact-pane") ?? agentCanvas ?? element;
    let active = true;
    let frameId = 0;
    let lastPlacement: string | undefined;
    let failed = false;
    let positionInFlight = false;
    let pendingPosition: [string, () => Promise<void>] | null = null;
    const setSnapshot = (value: string | null) =>
      setCoverSnapshot((prev) => {
        if (value === null) return prev === null ? prev : null;
        return prev?.[0] === tabId && prev[1] === value ? prev : [tabId, value];
      });
    const remembered = lastCoverSnapshots.get(tabId);
    if (remembered) setSnapshot(remembered);
    const applyCover = (snapshot: unknown) => {
      if (
        active &&
        lastPlacement === "covered" &&
        typeof snapshot === "string" &&
        COVER_SNAPSHOT_RE.test(snapshot)
      ) {
        rememberCoverSnapshot(tabId, snapshot);
        setSnapshot(snapshot);
      }
    };
    const update = (key: string, send: () => Promise<string | null | void>) => {
      const isHide = key === "hidden" || key === "covered";
      if (!isHide && positionInFlight) {
        pendingPosition = [key, send as () => Promise<void>];
        return;
      }
      if (lastPlacement === key) return;
      if (isHide) pendingPosition = null;
      else positionInFlight = true;
      lastPlacement = key;
      const queued = isHide
        ? trackHide(tabId, send)
        : afterPendingHide(tabId, send);
      void queued
        .then((result) => {
          if (!active) return;
          if (failed) {
            failed = false;
            onError(null);
          }
          if (key === "covered") applyCover(result);
          else if (lastPlacement === key && !pendingPosition) setSnapshot(null);
        })
        .catch((cause) => {
          if (lastPlacement === key) lastPlacement = undefined;
          if (!active) return;
          failed = true;
          onError(browserErrorMessage(cause));
        })
        .finally(() => {
          if (isHide) return;
          positionInFlight = false;
          const next = pendingPosition;
          pendingPosition = null;
          if (
            active &&
            next &&
            lastPlacement !== "hidden" &&
            lastPlacement !== "covered"
          )
            update(next[0], next[1]);
        });
    };
    const place = () => {
      cancelAnimationFrame(frameId);
      if (center?.getAttribute("aria-hidden") === "true" || hiddenRef.current) {
        update("hidden", () => hideBrowser(tabId));
        return;
      }
      if (isNativePageDragCovered()) {
        update("covered", () => coverBrowser(tabId));
        return;
      }
      frameId = requestAnimationFrame(() => {
        const rect = element.getBoundingClientRect();
        const canvasRect = agentCanvas?.getBoundingClientRect() ?? rect;
        const toolbarBottom = agentCanvas
          ? (surface.current
              ?.querySelector(".browser-surface__toolbar")
              ?.getBoundingClientRect().bottom ?? canvasRect.top)
          : rect.top;
        const left = Math.max(rect.left, canvasRect.left);
        const top = Math.max(rect.top, canvasRect.top, toolbarBottom);
        const width = Math.min(rect.right, canvasRect.right) - left;
        const height = Math.min(rect.bottom, canvasRect.bottom) - top;
        if (width < 1 || height < 1) {
          update("hidden", () => hideBrowser(tabId));
          return;
        }
        if (nativePageOverlapped(new DOMRect(left, top, width, height))) {
          update("covered", () => coverBrowser(tabId));
          return;
        }
        const bounds = { x: left, y: top, width, height };
        update(JSON.stringify([bounds, window.devicePixelRatio]), () =>
          positionBrowser(tabId, bounds),
        );
      });
    };
    // Another display scale moves the native pixel grid even when the CSS
    // rectangle is unchanged, so the page is placed again on every change.
    let resolution: MediaQueryList | null = null;
    const watchResolution = () => {
      resolution?.removeEventListener("change", onResolution);
      resolution =
        window.matchMedia?.(`(resolution: ${window.devicePixelRatio}dppx)`) ??
        null;
      resolution?.addEventListener("change", onResolution);
    };
    const onResolution = () => {
      watchResolution();
      place();
    };
    placeRef.current = place;
    if (liveSnapshotRef) liveSnapshotRef.current = applyCover;
    watchResolution();
    const observer = new ResizeObserver(place);
    observer.observe(element);
    // A centred device moves without resizing when its frame does.
    if (element.parentElement) observer.observe(element.parentElement);
    if (agentCanvas) observer.observe(agentCanvas);
    const visibilityObserver = new MutationObserver(place);
    if (center)
      visibilityObserver.observe(center, {
        attributes: true,
        attributeFilter: ["aria-hidden"],
      });
    const unsubscribe = subscribeNativePageLayers(place);
    // Hide the native browser surface synchronously before leaving Agent mode
    // so it never draws over the incoming Editor surface for a frame.
    const unsubscribeMode = subscribeWorkbenchWindowMode((mode) => {
      if (mode === "editor") {
        cancelAnimationFrame(frameId);
        update("hidden", () => hideBrowser(tabId));
      } else {
        const cached = lastCoverSnapshots.get(tabId);
        if (cached) setSnapshot(cached);
        place();
      }
    });
    const onScroll = ({ target }: Event) => {
      if (
        target === window ||
        target === document ||
        (target instanceof Element && target.contains(element))
      )
        place();
    };
    const onMotionEnd = ({ target }: Event) => {
      if (target === motionHost || target === agentCanvas || target === element)
        place();
    };
    motionHost.addEventListener("animationend", onMotionEnd);
    motionHost.addEventListener("transitionend", onMotionEnd);
    window.addEventListener("resize", place);
    window.addEventListener("scroll", onScroll, true);
    place();
    return () => {
      active = false;
      placeRef.current = () => undefined;
      if (liveSnapshotRef) liveSnapshotRef.current = null;
      cancelAnimationFrame(frameId);
      observer.disconnect();
      unsubscribe();
      unsubscribeMode();
      visibilityObserver.disconnect();
      resolution?.removeEventListener("change", onResolution);
      motionHost.removeEventListener("animationend", onMotionEnd);
      motionHost.removeEventListener("transitionend", onMotionEnd);
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", onScroll, true);
      setSnapshot(null);
      void trackHide(tabId, () => hideBrowser(tabId)).catch(() => undefined);
    };
  }, [tabId, frame, surface, onError, liveSnapshotRef]);
  return coverSnapshot?.[0] === tabId ? coverSnapshot[1] : null;
}
