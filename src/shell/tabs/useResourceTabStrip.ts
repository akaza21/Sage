import { useLayoutEffect, type KeyboardEvent, type RefObject } from "react";
import type { WorkbenchTab } from "../../domain/chat";

import {
  handleTabListKeyDown,
  tabListTabs,
  type TabListActivation,
} from "../../ui/tabListKeys";
import { createDeferredResizeObserver } from "../../ui/resizeSession";

function tabRow(tab: HTMLElement): HTMLElement {
  return tab.closest<HTMLElement>(".tab") ?? tab;
}

function scrollPadding(strip: HTMLElement) {
  const style = getComputedStyle(strip);
  return {
    left: parseFloat(style.scrollPaddingLeft) || 0,
    right: parseFloat(style.scrollPaddingRight) || 0,
  };
}

/** `scrollIntoView` would also scroll any scrollable pane around the strip. */
function revealInStrip(strip: HTMLElement, row: HTMLElement) {
  const bounds = strip.getBoundingClientRect();
  const rect = row.getBoundingClientRect();
  const padding = scrollPadding(strip);
  const left = bounds.left + padding.left;
  const right = bounds.right - padding.right;
  if (rect.left < left) strip.scrollLeft -= left - rect.left;
  else if (rect.right > right) strip.scrollLeft += rect.right - right;
}

const EDGE_TOLERANCE_PX = 1;

/**
 * `data-overflow` names the edges that hide tabs ("start", "end"), for the
 * stylesheet's fades.
 */
function markOverflowEdges(
  strip: HTMLElement,
  onOverflowChange?: (overflowing: boolean) => void,
) {
  const hidden = strip.scrollWidth - strip.clientWidth;
  onOverflowChange?.(hidden > EDGE_TOLERANCE_PX);
  const edges = [
    strip.scrollLeft > EDGE_TOLERANCE_PX ? "start" : "",
    strip.scrollLeft < hidden - EDGE_TOLERANCE_PX ? "end" : "",
  ]
    .filter(Boolean)
    .join(" ");
  if ((strip.dataset.overflow ?? "") === edges) return;
  if (edges) strip.dataset.overflow = edges;
  else delete strip.dataset.overflow;
}

/** A trackpad pinch arrives as a wheel with Ctrl held, and is left alone. */
function scrollWithWheel(event: WheelEvent) {
  const strip = event.currentTarget as HTMLElement;
  if (
    event.ctrlKey ||
    Math.abs(event.deltaY) <= Math.abs(event.deltaX) ||
    strip.scrollWidth <= strip.clientWidth
  )
    return;
  event.preventDefault();
  strip.scrollLeft += event.deltaY;
}

function syncTabStop(strip: HTMLElement): HTMLElement | undefined {
  const tabs = tabListTabs(strip);
  const selected = tabs.find(
    (tab) => tab.getAttribute("aria-selected") === "true",
  );
  const stop = selected ?? tabs[0];
  for (const tab of tabs) tab.tabIndex = tab === stop ? 0 : -1;
  return tabs.find((tab) => tab === document.activeElement) ?? selected;
}

function revealSelectedTab(strip: HTMLElement) {
  const shown = syncTabStop(strip);
  if (shown) revealInStrip(strip, tabRow(shown));
}

export interface ResourceTabStripOptions {
  activation?: TabListActivation;
  /** A change reveals the selected tab before paint. */
  revealKey?: string | null;
  onOverflowChange?: (overflowing: boolean) => void;
}

export function useResourceTabStrip(
  ref: RefObject<HTMLElement | null>,
  {
    activation = "automatic",
    revealKey,
    onOverflowChange,
  }: ResourceTabStripOptions = {},
) {
  useLayoutEffect(() => {
    const strip = ref.current;
    if (!strip) return;
    const observed = new Set<HTMLElement>();
    const reveal = () => {
      const rows = new Set(tabListTabs(strip).map(tabRow));
      for (const row of observed) {
        if (!rows.has(row)) {
          resize?.unobserve(row);
          observed.delete(row);
        }
      }
      for (const row of rows) {
        if (!observed.has(row)) {
          resize?.observe(row);
          observed.add(row);
        }
      }
      revealSelectedTab(strip);
      markOverflowEdges(strip, onOverflowChange);
    };
    const syncStrip = (entries?: readonly ResizeObserverEntry[]) => {
      markOverflowEdges(strip, onOverflowChange);
      const shown = syncTabStop(strip);
      const row = shown ? tabRow(shown) : null;
      if (
        row &&
        (!entries ||
          entries.some((e) => e.target === strip || e.target === row))
      )
        revealInStrip(strip, row);
    };
    // A background tab growing (a status dot, a favicon, a Git mark) must not
    // undo manual scrolling.
    const { observer: resize, disconnect: disconnectResize } =
      createDeferredResizeObserver(syncStrip, syncStrip);
    resize?.observe(strip);
    const onScroll = () => markOverflowEdges(strip, onOverflowChange);
    strip.addEventListener("scroll", onScroll, { passive: true });
    // Not passive: a wheel the strip consumes must not also scroll the page.
    strip.addEventListener("wheel", scrollWithWheel, { passive: false });
    reveal();
    const mutation = new MutationObserver((records) => {
      if (
        records.some(
          (record) =>
            record.type === "attributes" ||
            [...record.addedNodes, ...record.removedNodes].some(
              (node) =>
                node instanceof Element &&
                (node.matches('[role="tab"]') ||
                  node.querySelector('[role="tab"]')),
            ),
        )
      )
        reveal();
    });
    mutation.observe(strip, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["aria-selected"],
    });
    return () => {
      disconnectResize();
      strip.removeEventListener("scroll", onScroll);
      strip.removeEventListener("wheel", scrollWithWheel);
      mutation.disconnect();
    };
  }, [ref]);

  useLayoutEffect(() => {
    if (!ref.current) return;
    revealSelectedTab(ref.current);
    markOverflowEdges(ref.current, onOverflowChange);
  }, [onOverflowChange, ref, revealKey]);

  return (event: KeyboardEvent<HTMLElement>) => {
    const strip = ref.current;
    handleTabListKeyDown(event, strip, "horizontal", activation, (tab) => {
      if (strip) revealInStrip(strip, tabRow(tab));
    });
  };
}

export function closableTabs(
  candidates: readonly WorkbenchTab[],
  allTabs: readonly WorkbenchTab[],
): WorkbenchTab[] {
  let remainingChats = allTabs.filter((item) => item.kind === "chat").length;
  return candidates.filter((candidate) => {
    if (candidate.pinned) return false;
    if (candidate.kind === "chat") {
      if (remainingChats <= 1) return false;
      remainingChats -= 1;
    }
    return true;
  });
}

export function closeBatch(
  candidates: readonly WorkbenchTab[],
  closeTab: (tabId: string) => void,
) {
  let firstDirty: WorkbenchTab | null = null;
  for (const candidate of candidates) {
    if (candidate.dirty) {
      firstDirty ??= candidate;
      continue;
    }
    closeTab(candidate.id);
  }
  if (firstDirty) closeTab(firstDirty.id);
}
