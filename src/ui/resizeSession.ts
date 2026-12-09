import { useLayoutEffect, useRef, type RefObject } from "react";
import { beginNativePageDragCover, once } from "./nativePageLayers";

let depth = 0;
let releaseCover: (() => void) | null = null;
let shield: HTMLDivElement | null = null;
const marked = new Set<HTMLElement>();
const settled = new Set<() => void>();

const mark = (el: HTMLElement | null | undefined) => {
  if (el) {
    el.dataset.resizing = "true";
    marked.add(el);
  }
};

export const isResizing = () => depth > 0;

export const onResizeSettled = (listener: () => void): (() => void) => {
  settled.add(listener);
  return () => void settled.delete(listener);
};

export function createDeferredResizeObserver(
  onEntries: (entries: readonly ResizeObserverEntry[]) => void,
  onSettled: () => void,
  onResizing?: () => void,
): { observer: ResizeObserver | null; disconnect: () => void } {
  if (typeof ResizeObserver === "undefined") {
    return { observer: null, disconnect: () => {} };
  }
  let dirty = false;
  const observer = new ResizeObserver((entries) => {
    if (depth > 0) {
      dirty = true;
      onResizing?.();
    } else onEntries(entries);
  });
  const unsub = onResizeSettled(() => {
    if (dirty) {
      dirty = false;
      onSettled();
    }
  });
  return {
    observer,
    disconnect: () => (unsub(), observer.disconnect()),
  };
}

export function observeResizeSettled(
  target: Element,
  callback: (entries?: readonly ResizeObserverEntry[]) => void,
): () => void {
  const { observer, disconnect } = createDeferredResizeObserver(
    callback,
    callback,
  );
  observer?.observe(target);
  return disconnect;
}

export function beginResize(
  cursor = "col-resize",
  extra?: HTMLElement | null,
): () => void {
  const doc = globalThis.document;
  if (++depth === 1) {
    releaseCover = beginNativePageDragCover();
    doc?.querySelectorAll<HTMLElement>(".workbench__body").forEach(mark);
  }
  mark(extra);
  if (doc?.body) {
    if (!shield?.isConnected) {
      shield = doc.createElement("div");
      shield.className = "sage-resize-shield";
      shield.ariaHidden = "true";
      doc.body.appendChild(shield);
    }
    shield.style.cursor = cursor;
  }
  return once(() => {
    if (--depth > 0) return;
    depth = 0;
    shield?.remove();
    shield = null;
    for (const el of marked) delete el.dataset.resizing;
    marked.clear();
    const release = releaseCover;
    releaseCover = null;
    release?.();
    for (const fn of [...settled]) {
      try {
        fn();
      } catch {
        // Keep flushing remaining listeners.
      }
    }
  });
}

export function useEnterMotion(
  ref: RefObject<HTMLElement | null>,
  open: boolean,
): void {
  const prev = useRef(false);
  useLayoutEffect(() => {
    const el = ref.current;
    const was = prev.current;
    prev.current = open;
    if (!el || !open) return void (el && delete el.dataset.entering);
    if (was) return;
    el.dataset.entering = "true";
    let dead = false;
    let frame = 0;
    const clear = () => {
      if (!dead) delete el.dataset.entering;
    };
    if (el.getAnimations) {
      frame = requestAnimationFrame(() => {
        if (dead) return;
        const anims = el
          .getAnimations({ subtree: true })
          .filter((a) => a.effect?.getTiming().iterations !== Infinity);
        if (!anims.length) clear();
        else void Promise.allSettled(anims.map((a) => a.finished)).then(clear);
      });
    } else el.addEventListener("animationend", clear, { once: true });
    return () => {
      dead = true;
      cancelAnimationFrame(frame);
      el.removeEventListener("animationend", clear);
      delete el.dataset.entering;
    };
  }, [ref, open]);
}
