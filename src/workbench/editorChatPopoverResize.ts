import type { CSSProperties } from "react";

export type ResizeEdge = "n" | "s" | "e" | "w" | "ne" | "nw" | "se" | "sw";

export interface FloatingBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

export const FLOATING_DEFAULT_WIDTH = 380;
export const FLOATING_DEFAULT_HEIGHT = 480;
const MIN_W = 300;
const MIN_H = 260;
const MARGIN = 12;

export const RESIZE_EDGES: readonly ResizeEdge[] = [
  "n",
  "s",
  "e",
  "w",
  "ne",
  "nw",
  "se",
  "sw",
];

const clamp = (v: number, lo: number, hi: number) =>
  Math.min(hi, Math.max(lo, Math.round(v)));

function bounds() {
  if (typeof window === "undefined") return [1200, 800] as const;
  return [
    Math.max(MIN_W, window.innerWidth - MARGIN * 2),
    Math.max(MIN_H, window.innerHeight - 64 - MARGIN * 2),
  ] as const;
}

export function clampFloatingBox(box: FloatingBox): FloatingBox {
  const [maxW, maxH] = bounds();
  const w = clamp(box.w, MIN_W, maxW);
  const h = clamp(box.h, MIN_H, maxH);
  return {
    w,
    h,
    x: clamp(box.x, -Math.max(0, maxW - w), 0),
    y: clamp(box.y, -Math.max(0, maxH - h), 0),
  };
}

export function resizeFloatingBox(
  o: FloatingBox,
  edge: ResizeEdge,
  dx: number,
  dy: number,
): FloatingBox {
  const [maxW, maxH] = bounds();
  let { x, y, w, h } = o;
  if (edge.includes("w"))
    w = clamp(o.w - dx, MIN_W, Math.max(MIN_W, maxW + o.x));
  else if (edge.includes("e")) {
    w = clamp(o.w + dx, MIN_W, Math.min(maxW, o.w - o.x));
    x = o.x + w - o.w;
  }
  if (edge.includes("n"))
    h = clamp(o.h - dy, MIN_H, Math.max(MIN_H, maxH + o.y));
  else if (edge.includes("s")) {
    h = clamp(o.h + dy, MIN_H, Math.min(maxH, o.h - o.y));
    y = o.y + h - o.h;
  }
  return clampFloatingBox({ x, y, w, h });
}

export function applyFloatingBoxStyle(el: HTMLElement | null, b: FloatingBox) {
  if (!el) return;
  for (const [k, v] of Object.entries(b))
    el.style.setProperty(`--editor-chat-${k}`, `${v}px`);
}

export function resizeHandleStyle(e: ResizeEdge): CSSProperties {
  const s: CSSProperties = { cursor: `${e}-resize` };
  if (e.length === 2) Object.assign(s, { width: 12, height: 12, zIndex: 3 });
  else if (e === "n" || e === "s")
    Object.assign(s, { left: 10, right: 10, height: 5 });
  else Object.assign(s, { top: 10, bottom: 10, width: 6 });
  if (e.includes("n")) s.top = 0;
  if (e.includes("s")) s.bottom = 0;
  if (e.includes("w")) s.left = 0;
  if (e.includes("e")) s.right = 0;
  return s;
}
