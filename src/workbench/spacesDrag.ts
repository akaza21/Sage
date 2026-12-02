import { useEffect, useSyncExternalStore } from "react";
import { usePinnedAppsStore } from "../app/pinnedAppsStore";
import { useWorkbenchStore } from "../app/store";

export interface BrowserTabDragState {
  tabId: string;
  url: string;
  title: string;
  favicon?: string;
  x: number;
  y: number;
  overRail: boolean;
}

const DRAG_THRESHOLD_PX = 8;

let dragSnapshot: BrowserTabDragState | null = null;
const dragListeners = new Set<() => void>();

let railPulsing = false;
let pulseTimer: number | null = null;
const pulseListeners = new Set<() => void>();

export function normalizeSpaceUrl(
  url: string | null | undefined,
): string | null {
  if (!url) return null;
  const trimmed = url.trim();
  if (!/^https?:\/\//i.test(trimmed)) return null;
  return trimmed.replace(/\/+$/, "").toLowerCase();
}

export function canPinBrowserUrl(url: string | null | undefined): boolean {
  return normalizeSpaceUrl(url) !== null;
}

export function hostnameForSpaceUrl(
  url: string,
  allowedOrigin?: string,
): string {
  try {
    return new URL(url).hostname;
  } catch {
    return (allowedOrigin ?? url).replace(/^https?:\/\//i, "");
  }
}

export function findSpaceForTab<
  T extends { id: string; url: string; boundTabId: string | null },
>(
  apps: readonly T[],
  tabId: string | null | undefined,
  url?: string | null,
): T | null {
  if (tabId) {
    const bound = apps.find((app) => app.boundTabId === tabId);
    if (bound) return bound;
  }
  const normalized = normalizeSpaceUrl(url);
  if (!normalized) return null;
  return apps.find((app) => normalizeSpaceUrl(app.url) === normalized) ?? null;
}

function syncDropZoneAttr(next: BrowserTabDragState | null) {
  const zone = document.querySelector<HTMLElement>("[data-spaces-drop-zone]");
  if (!zone) return;
  if (!next) zone.removeAttribute("data-spaces-drop-active");
  else
    zone.setAttribute(
      "data-spaces-drop-active",
      next.overRail ? "hover" : "ready",
    );
}

export function setBrowserTabDrag(next: BrowserTabDragState | null) {
  dragSnapshot = next;
  syncDropZoneAttr(next);
  for (const listener of dragListeners) listener();
}

export function useBrowserTabDrag(): BrowserTabDragState | null {
  return useSyncExternalStore(
    (listener) => {
      dragListeners.add(listener);
      return () => dragListeners.delete(listener);
    },
    () => dragSnapshot,
    () => dragSnapshot,
  );
}

export function triggerSpacesRailPulse() {
  if (pulseTimer !== null) window.clearTimeout(pulseTimer);
  railPulsing = true;
  for (const listener of pulseListeners) listener();
  pulseTimer = window.setTimeout(() => {
    pulseTimer = null;
    railPulsing = false;
    for (const listener of pulseListeners) listener();
  }, 600);
}

export function useSpacesRailPulsing(): boolean {
  return useSyncExternalStore(
    (listener) => {
      pulseListeners.add(listener);
      return () => pulseListeners.delete(listener);
    },
    () => railPulsing,
    () => railPulsing,
  );
}

function isPointOverSpacesRail(x: number, y: number): boolean {
  const zone = document.querySelector<HTMLElement>("[data-spaces-drop-zone]");
  if (!zone) return false;
  const rect = zone.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return false;
  return (
    x >= rect.left - 8 &&
    x <= rect.right + 24 &&
    y >= rect.top - 8 &&
    y <= rect.bottom + 8
  );
}

export async function pinTabToSpaces(
  tab: { id: string; url?: string | null; title?: string | null },
  projectId: string | null,
  scope: "global" | "project" = "global",
) {
  const effectiveProjectId =
    projectId ?? useWorkbenchStore.getState().project?.id ?? null;
  const store = usePinnedAppsStore.getState();
  const existing = findSpaceForTab(store.apps, tab.id, tab.url);
  if (existing) return existing;
  if (!tab.url) return null;
  return store.pin(
    {
      tabId: tab.id,
      url: tab.url,
      title: tab.title ?? undefined,
      scope: scope === "project" && effectiveProjectId ? "project" : "global",
      projectId:
        scope === "project" && effectiveProjectId
          ? effectiveProjectId
          : undefined,
    },
    effectiveProjectId,
  );
}

export async function toggleTabPinToSpaces(
  tab: { id: string; url?: string | null; title?: string | null },
  projectId: string | null,
) {
  const effectiveProjectId =
    projectId ?? useWorkbenchStore.getState().project?.id ?? null;
  const store = usePinnedAppsStore.getState();
  const existing = findSpaceForTab(store.apps, tab.id, tab.url);
  if (existing) {
    await store.unpin(existing.id, effectiveProjectId);
    return;
  }
  await pinTabToSpaces(tab, effectiveProjectId, "global");
}

export function useBrowserTabPointerDrag() {
  useEffect(() => {
    const onPointerDown = (event: PointerEvent) => {
      if (event.button !== 0 || !(event.target instanceof Element)) return;
      if (event.target.closest("button.tab__pin, button.tab__close")) return;
      const target = event.target.closest<HTMLElement>("[data-browser-tab-id]");
      const tabId = target?.getAttribute("data-browser-tab-id");
      if (!target || !tabId) return;
      const wb = useWorkbenchStore.getState();
      const tab = wb.tabs.find(
        (candidate) => candidate.id === tabId && candidate.kind === "browser",
      );
      if (!tab || !canPinBrowserUrl(tab.browserUrl)) return;
      const url = tab.browserUrl!.trim();
      const projectId = wb.project?.id ?? null;
      const pointerId = event.pointerId;
      const startX = event.clientX;
      const startY = event.clientY;
      let dragging = false;

      const cleanup = () => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        window.removeEventListener("keydown", onKeyDown, true);
        if (dragging) {
          try {
            target.releasePointerCapture?.(pointerId);
          } catch {
            // Ignore if capture was already released.
          }
        }
      };

      const onKeyDown = (keyEvent: KeyboardEvent) => {
        if (keyEvent.key !== "Escape") return;
        keyEvent.preventDefault();
        keyEvent.stopPropagation();
        cleanup();
        setBrowserTabDrag(null);
      };

      const onMove = (moveEvent: PointerEvent) => {
        if (moveEvent.pointerId !== pointerId) return;
        if (!dragging) {
          if (
            Math.hypot(moveEvent.clientX - startX, moveEvent.clientY - startY) <
            DRAG_THRESHOLD_PX
          ) {
            return;
          }
          dragging = true;
          try {
            target.setPointerCapture?.(pointerId);
          } catch {
            // Synthetic events or detached nodes may decline pointer capture.
          }
          window.addEventListener("keydown", onKeyDown, true);
        }
        setBrowserTabDrag({
          tabId: tab.id,
          url,
          title: tab.title,
          favicon: tab.favicon,
          x: moveEvent.clientX,
          y: moveEvent.clientY,
          overRail: isPointOverSpacesRail(moveEvent.clientX, moveEvent.clientY),
        });
      };

      const onCancel = (cancelEvent: PointerEvent) => {
        if (cancelEvent.pointerId !== pointerId) return;
        cleanup();
        if (dragging) setBrowserTabDrag(null);
      };

      const onUp = (upEvent: PointerEvent) => {
        if (upEvent.pointerId !== pointerId) return;
        const wasDragging = dragging;
        cleanup();
        if (!wasDragging) return;
        const suppressClick = (clickEvent: MouseEvent) => {
          clickEvent.preventDefault();
          clickEvent.stopPropagation();
        };
        window.addEventListener("click", suppressClick, true);
        window.setTimeout(
          () => window.removeEventListener("click", suppressClick, true),
          0,
        );
        const overRail = isPointOverSpacesRail(
          upEvent.clientX,
          upEvent.clientY,
        );
        setBrowserTabDrag(null);
        if (overRail) {
          void pinTabToSpaces(
            { id: tab.id, url, title: tab.title },
            projectId,
          ).then(() => triggerSpacesRailPulse());
        }
      };

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
    };

    document.addEventListener("pointerdown", onPointerDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      setBrowserTabDrag(null);
    };
  }, []);
}
