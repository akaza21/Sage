import {
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent,
  type RefObject,
} from "react";
import {
  reviewFilesForScope,
  type EditorChatPopoverMode,
  type EditorReviewSession,
} from "../../features/chat";
import { beginResize } from "../../ui/resizeSession";

export const activeReviewSession = (
  session: EditorReviewSession | null,
  projectId: string | null,
) => (session && projectId && session.projectId === projectId ? session : null);

export const reviewSessionFiles = (s: EditorReviewSession) => {
  const scoped = reviewFilesForScope(s, s.scope);
  return scoped.length ? scoped : (s.chatFiles ?? s.files);
};

export const reviewChatTitle = (raw: string | null | undefined) =>
  raw?.replace(/^Chat: /, "") || "Agent chat";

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
    Math.max(280, Math.min(820, vw - 360)),
    Math.max(300, vw - 24),
    Math.max(260, (globalThis.innerHeight || 888) - 88),
  ] as const;
};

const queryEditorDock = () =>
  globalThis.document?.querySelector<HTMLElement>(
    ".workbench--editor .workbench__body[data-editor-tools]",
  ) ?? null;

const setDock = (w: number | null) => {
  const s = queryEditorDock()?.style;
  if (!s) return;
  if (w === null) s.removeProperty("--editor-chat-docked-w");
  else s.setProperty("--editor-chat-docked-w", `${w}px`);
};

const clampBox = (b: Box): Box => {
  const [maxDock, mw, mh] = lim();
  const w = cl(b.w, 300, mw);
  const h = cl(b.h, 260, mh);
  return {
    w,
    h,
    x: cl(b.x, Math.min(0, w - mw), 0),
    y: cl(b.y, Math.min(0, h - mh), 0),
    dock: cl(b.dock, 280, maxDock),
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

type DragState = {
  ptr: {
    id: number;
    edge: ResizeEdge | "dock" | null;
    sx: number;
    sy: number;
    l: readonly [number, number, number];
    o: Box;
  } | null;
  f: number;
  endRoot: (() => void) | null;
  q: { box: Partial<Box>; mode: EditorChatPopoverMode } | null;
};

const stopDrag = (d: DragState) => {
  cancelAnimationFrame(d.f);
  d.f = 0;
  d.endRoot?.();
  d.endRoot = null;
};

export function useEditorChatResize(
  mode: EditorChatPopoverMode | undefined,
  cardRef: RefObject<HTMLElement | null>,
) {
  const live = useRef(DEF);
  const [widths, setWidths] = useState({
    w: DEF.w,
    dock: DEF.dock,
    host: null as HTMLElement | null,
  });
  const drag = useRef<DragState>({ ptr: null, f: 0, endRoot: null, q: null });

  const commit = (patch: Partial<Box>, targetMode = mode, syncState = true) => {
    const prev = live.current;
    const next = (live.current = clampBox({ ...prev, ...patch }));
    const host = queryEditorDock();
    setDock(targetMode === "docked" ? next.dock : null);
    const s = cardRef.current?.style;
    if (s) {
      for (const k of KEYS)
        if (targetMode === "floating")
          s.setProperty(`--editor-chat-${k}`, `${next[k]}px`);
        else if (targetMode === "docked")
          s.removeProperty(`--editor-chat-${k}`);
    }
    if (syncState)
      setWidths((c) =>
        c.w === next.w && c.dock === next.dock && c.host === host
          ? c
          : { w: next.w, dock: next.dock, host },
      );
  };

  useLayoutEffect(() => {
    if (mode !== "floating" && mode !== "docked") return setDock(null);
    const sync = () => commit({}, mode);
    sync();
    window.addEventListener("resize", sync);
    const d = drag.current;
    return () => {
      stopDrag(d);
      window.removeEventListener("resize", sync);
      if (mode === "docked") setDock(null);
    };
  }, [mode]);

  const schedulePreview = (
    patch: Partial<Box>,
    targetMode: "floating" | "docked",
  ) => {
    const d = drag.current;
    d.q = { box: patch, mode: targetMode };
    d.f ||= requestAnimationFrame(() => {
      d.f = 0;
      const pending = d.q;
      d.q = null;
      if (pending) commit(pending.box, pending.mode, false);
    });
  };

  const move = (e: PointerEvent<HTMLElement>) => {
    const g = drag.current.ptr;
    if (!g || g.id !== e.pointerId) return;
    const dx = e.clientX - g.sx;
    const ed = g.edge;
    if (ed === "dock")
      return schedulePreview({ dock: g.o.dock - dx }, "docked");
    const dy = e.clientY - g.sy;
    const [, mw, mh] = g.l;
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
    schedulePreview({ ...g.o, x, y, w, h }, "floating");
  };

  const end = (e: PointerEvent<HTMLElement>) => {
    const d = drag.current;
    if (d.ptr?.id !== e.pointerId) return;
    d.ptr = null;
    stopDrag(d);
    const pending = d.q;
    d.q = null;
    commit(pending?.box ?? {}, pending?.mode ?? mode);
  };

  const [maxDockWidth, maxWidth] = lim();

  return {
    dragProps: (edge: ResizeEdge | "dock" | null) => ({
      onPointerDown: (e: PointerEvent<HTMLElement>) => {
        if (
          e.button !== 0 ||
          (edge === "dock" ? mode !== "docked" : mode !== "floating") ||
          (!edge && (e.target as HTMLElement).closest("button"))
        )
          return;
        e.preventDefault();
        e.currentTarget.setPointerCapture?.(e.pointerId);
        const d = drag.current;
        const card = cardRef.current;
        d.endRoot ??= beginResize(
          edge ? `${edge === "dock" ? "col" : edge}-resize` : "grabbing",
          card,
        );
        const r = card?.getBoundingClientRect();
        const c = live.current;
        d.ptr = {
          id: e.pointerId,
          edge,
          sx: e.clientX,
          sy: e.clientY,
          l: lim(),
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
      onLostPointerCapture: end,
    }),
    onDockKey: (e: KeyboardEvent<HTMLElement>) => {
      const next =
        e.key === "Home"
          ? DEF.dock
          : e.key === "ArrowLeft"
            ? live.current.dock + 24
            : e.key === "ArrowRight"
              ? live.current.dock - 24
              : null;
      if (next === null) return;
      e.preventDefault();
      commit({ dock: next }, "docked");
    },
    onFloatKey: (e: KeyboardEvent<HTMLElement>) => {
      if (e.key === "Home") {
        e.preventDefault();
        commit({ ...DEF, dock: live.current.dock }, "floating");
        return;
      }
      const step = 24;
      const dx =
        e.key === "ArrowLeft" ? -step : e.key === "ArrowRight" ? step : 0;
      const dy = e.key === "ArrowUp" ? -step : e.key === "ArrowDown" ? step : 0;
      if (!dx && !dy) return;
      e.preventDefault();
      const c = live.current;
      commit(
        e.shiftKey
          ? { x: c.x + dx, y: c.y + dy }
          : { w: c.w - dx, h: c.h - dy },
        "floating",
      );
    },
    width: widths.w,
    dockWidth: widths.dock,
    host: widths.host,
    maxWidth,
    maxDockWidth,
    toDocked: () => commit({ dock: live.current.w }, "docked"),
    toFloating: () => commit({ w: live.current.dock, x: 0, y: 0 }, "floating"),
  };
}
