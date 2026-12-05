import { useEffect, useRef, useState, type RefObject } from "react";
import type { TurnProjection } from "../../domain/acp";
import type { TurnListNavigation } from "./chatScroll";

export interface ChatViewport {
  visibleIds: readonly string[];
  /** Scrollport top relative to its chat surface. */
  top: number;
  height: number;
}

const EMPTY: ChatViewport = { visibleIds: [], top: 0, height: 0 };

function sameIds(left: readonly string[], right: readonly string[]) {
  return (
    left.length === right.length &&
    left.every((id, index) => id === right[index])
  );
}

/**
 * Use virtual offsets or IntersectionObserver for visibility; avoid per-turn
 * layout reads on scroll. Measure scrollport geometry on mount and resize.
 */
export function useChatViewport(
  scrollport: HTMLElement | null,
  turns: readonly TurnProjection[],
  navigationRef: RefObject<TurnListNavigation | null>,
): ChatViewport {
  const [viewport, setViewport] = useState(EMPTY);
  const schedule = useRef<() => void>(() => {});
  useEffect(() => {
    if (!scrollport) return;
    const surface = scrollport.closest(".chat-surface") ?? scrollport;
    const intersecting = new Set<string>();
    const observed = new Set<HTMLElement>();
    let top = 0;
    let height = 0;
    let frame: number | null = null;
    let rescan = true;
    const intersection =
      typeof IntersectionObserver === "undefined"
        ? null
        : new IntersectionObserver(
            (entries) => {
              for (const entry of entries) {
                const id = (entry.target as HTMLElement).dataset.turnId;
                if (id)
                  intersecting[entry.isIntersecting ? "add" : "delete"](id);
              }
              request();
            },
            { root: scrollport },
          );
    const read = () => {
      frame = null;
      if (rescan) {
        rescan = false;
        const rows = new Set(
          scrollport.querySelectorAll<HTMLElement>(".acp-turn"),
        );
        for (const row of observed)
          if (!rows.has(row)) {
            intersection?.unobserve(row);
            observed.delete(row);
            intersecting.delete(row.dataset.turnId ?? "");
          }
        for (const row of rows)
          if (!observed.has(row)) {
            observed.add(row);
            intersection?.observe(row);
          }
      }
      const visibleIds =
        navigationRef.current?.visibleTurnIds() ??
        [...observed]
          .map((row) => row.dataset.turnId!)
          .filter((id) => intersecting.has(id));
      setViewport((value) =>
        sameIds(value.visibleIds, visibleIds) &&
        value.top === top &&
        value.height === height
          ? value
          : { visibleIds, top, height },
      );
    };
    const request = () => {
      frame ??= requestAnimationFrame(read);
    };
    const measure = () => {
      const port = scrollport.getBoundingClientRect();
      top = port.top - surface.getBoundingClientRect().top;
      height = scrollport.clientHeight || port.height;
    };
    schedule.current = () => {
      rescan = true;
      request();
    };
    const mutation = new MutationObserver(schedule.current);
    mutation.observe(
      scrollport.querySelector(".acp-virtual-turns,.message-list__content") ??
        scrollport,
      { childList: true },
    );
    const resize =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(() => {
            measure();
            request();
          });
    resize?.observe(scrollport);
    const onScroll = () => {
      if (navigationRef.current) request();
    };
    scrollport.addEventListener("scroll", onScroll, { passive: true });
    measure();
    read();
    return () => {
      schedule.current = () => {};
      scrollport.removeEventListener("scroll", onScroll);
      mutation.disconnect();
      resize?.disconnect();
      intersection?.disconnect();
      if (frame !== null) cancelAnimationFrame(frame);
    };
  }, [scrollport, navigationRef]);
  const seenTurns = useRef(turns);
  useEffect(() => {
    if (seenTurns.current === turns) return;
    seenTurns.current = turns;
    schedule.current();
  }, [turns]);
  return viewport;
}
