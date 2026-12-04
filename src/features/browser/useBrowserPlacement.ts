import { useEffect, useRef, useState, type RefObject } from "react";
import {
  nativePageOverlapped,
  subscribeNativePageLayers,
} from "../../ui/nativePageLayers";
import { browserErrorMessage } from "./browserTabEvents";
import {
  coverBrowser,
  hideBrowser,
  positionBrowser,
} from "../../ports/nativeBrowserPort";

const COVER_SNAPSHOT_RE = /^data:image\/(jpeg|png);base64,[A-Za-z0-9+/=]+$/;
const pendingHide = new Map<string, Promise<unknown>>();

function trackHide<T>(tabId: string, run: () => Promise<T>): Promise<T> {
  const prev = pendingHide.get(tabId);
  const next = prev ? prev.catch(() => undefined).then(run) : run();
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
    null,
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
    let active = true;
    let frameId = 0;
    let lastPlacement: string | undefined;
    let failed = false;
    const update = (key: string, send: () => Promise<string | null | void>) => {
      if (lastPlacement === key) return;
      lastPlacement = key;
      if (key !== "covered") setCoverSnapshot(null);
      const queued =
        key === "hidden" || key === "covered"
          ? trackHide(tabId, send)
          : afterPendingHide(tabId, send);
      void queued
        .then((result) => {
          if (!active) return;
          if (failed) {
            failed = false;
            onError(null);
          }
          if (
            key === "covered" &&
            lastPlacement === "covered" &&
            typeof result === "string" &&
            COVER_SNAPSHOT_RE.test(result)
          ) {
            setCoverSnapshot([tabId, result]);
          }
        })
        .catch((cause) => {
          if (lastPlacement === key) lastPlacement = undefined;
          if (!active) return;
          failed = true;
          onError(browserErrorMessage(cause));
        });
    };
    const place = () => {
      cancelAnimationFrame(frameId);
      // The page is a native window above Sage's DOM, so it hides while the
      // centre pane is hidden, and a resize must not show it again.
      if (center?.getAttribute("aria-hidden") === "true" || hiddenRef.current) {
        update("hidden", () => hideBrowser(tabId));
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
    if (liveSnapshotRef) {
      liveSnapshotRef.current = (snapshot: string) => {
        if (
          active &&
          lastPlacement === "covered" &&
          COVER_SNAPSHOT_RE.test(snapshot)
        )
          setCoverSnapshot([tabId, snapshot]);
      };
    }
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
    const onScroll = ({ target }: Event) => {
      if (
        target === window ||
        target === document ||
        (target instanceof Element && target.contains(element))
      )
        place();
    };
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
      visibilityObserver.disconnect();
      resolution?.removeEventListener("change", onResolution);
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", onScroll, true);
      setCoverSnapshot(null);
      void trackHide(tabId, () => hideBrowser(tabId)).catch(() => undefined);
    };
  }, [tabId, frame, surface, onError, liveSnapshotRef]);
  return coverSnapshot?.[0] === tabId ? coverSnapshot[1] : null;
}
