import {
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent,
  type RefObject,
} from "react";
import type { EditorChatPopoverMode } from "../../app/editor/editorReviewScopeStore";

export type ResizeEdge = "n" | "s" | "e" | "w" | "ne" | "nw" | "se" | "sw";
type Box = { x: number; y: number; w: number; h: number; dock: number };

export const RESIZE_EDGES = "n s e w ne nw se sw".split(
  " ",
) as readonly ResizeEdge[];
const DEF: Box = { x: 0, y: 0, w: 380, h: 480, dock: 360 };
const KEYS = ["x", "y", "w", "h"] as const;
const cl = (v: number, lo: number, hi: number) =>
  Math.min(hi, Math.max(lo, Math.round(v)));
const lim = () => {
  const vw = globalThis.innerWidth || 1380;
  return [
    vw,
    Math.max(300, vw - 24),
    Math.max(260, (globalThis.innerHeight || 888) - 88),
  ] as const;
};

const setDock = (w: number | null) => {
  if (typeof document === "undefined") return;
  const s = document.documentElement.style;
  if (w === null) s.removeProperty("--editor-chat-docked-w");
  else s.setProperty("--editor-chat-docked-w", `${w}px`);
};

const clampBox = (b: Box): Box => {
  const [vw, mw, mh] = lim();
  const w = cl(b.w, 300, mw);
  const h = cl(b.h, 260, mh);
  return {
    w,
    h,
    x: cl(b.x, Math.min(0, w - mw), 0),
    y: cl(b.y, Math.min(0, h - mh), 0),
    dock: cl(b.dock, 280, Math.max(280, Math.min(820, vw - 360))),
  };
};

export const edgeStyle = (e: ResizeEdge): CSSProperties => ({
  cursor: `${e}-resize`,
  ...(e.length === 2
    ? { width: 12, height: 12, zIndex: 3 }
    : e === "n" || e === "s"
      ? { insetInline: 10, height: 5 }
      : { insetBlock: 10, width: 6 }),
  ...(e.includes("n") ? { top: 0 } : undefined),
  ...(e.includes("s") ? { bottom: 0 } : undefined),
  ...(e.includes("w") ? { left: 0 } : undefined),
  ...(e.includes("e") ? { right: 0 } : undefined),
});

export function useEditorChatResize(
  mode: EditorChatPopoverMode | undefined,
  cardRef: RefObject<HTMLElement | null>,
) {
  const live = useRef(DEF);
  const [widths, setWidths] = useState({ w: DEF.w, dock: DEF.dock });
  const drag = useRef<{
    id: number;
    edge: ResizeEdge | "dock" | null;
    sx: number;
    sy: number;
    o: Box;
  } | null>(null);

  const paint = (b: Box, targetMode = mode) => {
    const s = cardRef.current?.style;
    if (targetMode === "floating") {
      setDock(null);
      if (s)
        for (const k of KEYS) s.setProperty(`--editor-chat-${k}`, `${b[k]}px`);
    } else if (targetMode === "docked") {
      setDock(b.dock);
      if (s) for (const k of KEYS) s.removeProperty(`--editor-chat-${k}`);
    } else setDock(null);
  };

  const commit = (patch: Partial<Box>, targetMode = mode) => {
    const prev = live.current;
    const next = (live.current = clampBox({ ...prev, ...patch }));
    paint(next, targetMode);
    if (next.w !== prev.w || next.dock !== prev.dock)
      setWidths({ w: next.w, dock: next.dock });
  };

  useLayoutEffect(() => {
    if (mode !== "floating" && mode !== "docked") return setDock(null);
    const sync = () => commit({}, mode);
    sync();
    window.addEventListener("resize", sync);
    return () => {
      window.removeEventListener("resize", sync);
      if (mode === "docked") setDock(null);
    };
  }, [mode]);

  const move = (e: PointerEvent<HTMLElement>) => {
    const g = drag.current;
    if (!g || g.id !== e.pointerId) return;
    const dx = e.clientX - g.sx;
    const ed = g.edge;
    if (ed === "dock") return commit({ dock: g.o.dock - dx }, "docked");
    const dy = e.clientY - g.sy;
    const [, mw, mh] = lim();
    let { x, y, w, h } = g.o;
    if (!ed) {
      x += dx;
      y += dy;
    } else {
      if (ed.includes("w")) w = cl(w - dx, 300, Math.max(300, mw + x));
      if (ed.includes("e"))
        x += (w = cl(w + dx, 300, Math.min(mw, w - x))) - g.o.w;
      if (ed.includes("n")) h = cl(h - dy, 260, Math.max(260, mh + y));
      if (ed.includes("s"))
        y += (h = cl(h + dy, 260, Math.min(mh, h - y))) - g.o.h;
    }
    commit({ ...g.o, x, y, w, h }, "floating");
  };

  const end = (e: PointerEvent<HTMLElement>) => {
    if (drag.current?.id === e.pointerId) drag.current = null;
  };

  return {
    dragProps: (edge: ResizeEdge | "dock" | null) => ({
      onPointerDown: (e: PointerEvent<HTMLElement>) => {
        if (
          e.button !== 0 ||
          (edge === "dock" ? mode !== "docked" : mode !== "floating") ||
          (!edge && (e.target as HTMLElement).closest("button"))
        )
          return;
        e.currentTarget.setPointerCapture?.(e.pointerId);
        const r = cardRef.current?.getBoundingClientRect();
        const c = live.current;
        drag.current = {
          id: e.pointerId,
          edge,
          sx: e.clientX,
          sy: e.clientY,
          o: {
            ...c,
            w: r?.width || c.w,
            h: r?.height || c.h,
            dock: r?.width || c.dock,
          },
        };
      },
      onPointerMove: move,
      onPointerUp: end,
      onPointerCancel: end,
    }),
    onDockKey: (e: KeyboardEvent<HTMLElement>) => {
      if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
        e.preventDefault();
        commit(
          { dock: live.current.dock + (e.key === "ArrowLeft" ? 24 : -24) },
          "docked",
        );
      } else if (e.key === "Home") {
        e.preventDefault();
        commit({ dock: DEF.dock }, "docked");
      }
    },
    onFloatKey: (e: KeyboardEvent<HTMLElement>) => {
      if (e.key === "Home") {
        e.preventDefault();
        commit({ w: DEF.w, h: DEF.h, x: DEF.x, y: DEF.y }, "floating");
        return;
      }
      const step = 24;
      const dx =
        e.key === "ArrowLeft" ? -step : e.key === "ArrowRight" ? step : 0;
      const dy = e.key === "ArrowUp" ? -step : e.key === "ArrowDown" ? step : 0;
      if (!dx && !dy) return;
      e.preventDefault();
      const c = live.current;
      if (e.shiftKey) {
        commit({ x: c.x + dx, y: c.y + dy }, "floating");
      } else {
        commit({ w: c.w - dx, h: c.h - dy }, "floating");
      }
    },
    width: widths.w,
    dockWidth: widths.dock,
    maxWidth: lim()[1],
    maxDockWidth: Math.max(280, Math.min(820, lim()[0] - 360)),
    toDocked: () => commit({ dock: live.current.w }, "docked"),
    toFloating: () => commit({ w: live.current.dock, x: 0, y: 0 }, "floating"),
  };
}
