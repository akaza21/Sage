import { create } from "zustand";
import { useLayoutEffect, type RefObject } from "react";

const MAX_NATIVE_PAGE_LAYERS = 32;
type Coverage = "overlap" | "window";
const layerState = create(() => ({
  layers: [] as { element: HTMLElement; coverage: Coverage }[],
  overflow: 0,
  dragCover: 0,
}));

export const subscribeNativePageLayers = layerState.subscribe;

let documentResizeDepth = 0;

function once(fn: () => void): () => void {
  let done = false;
  return () => {
    if (done) return;
    done = true;
    fn();
  };
}

/** Marks `:root[data-resizing]` across active pointer drags with ref-counted cleanup. */
export function beginDocumentResize(mode: "col" | "true" = "true"): () => void {
  const root = globalThis.document?.documentElement;
  documentResizeDepth += 1;
  if (root) root.dataset.resizing = mode;
  return once(() => {
    if (!--documentResizeDepth && root) delete root.dataset.resizing;
  });
}

export const isNativePageDragCovered = () =>
  layerState.getState().dragCover > 0;

const stepDragCover = (delta: number) =>
  layerState.setState((s) => ({ dragCover: Math.max(0, s.dragCover + delta) }));

export function beginNativePageDragCover(): () => void {
  stepDragCover(1);
  return once(() => stepDragCover(-1));
}

export function nativePageOverlapped(page: DOMRectReadOnly): boolean {
  const { layers, overflow, dragCover } = layerState.getState();
  return (
    overflow > 0 ||
    dragCover > 0 ||
    layers.some(({ element, coverage }) => {
      if (!element.isConnected) return false;
      const st = getComputedStyle(element);
      if (st.display === "none" || st.visibility === "hidden") return false;
      if (coverage === "window") return true;
      const r = element.getBoundingClientRect();
      return (
        r.width > 0 &&
        r.height > 0 &&
        r.left < page.right &&
        r.right > page.left &&
        r.top < page.bottom &&
        r.bottom > page.top
      );
    })
  );
}

export function useNativePageLayer(
  ref: RefObject<HTMLElement | null>,
  {
    open = true,
    portalRoot,
    coverage = "overlap",
  }: {
    open?: boolean;
    portalRoot?: HTMLElement;
    coverage?: Coverage;
  } = {},
) {
  useLayoutEffect(() => {
    const layer = ref.current;
    if (!open || !layer) return;
    const admitted =
      layerState.getState().layers.length < MAX_NATIVE_PAGE_LAYERS;
    layerState.setState((s) =>
      admitted
        ? { layers: [...s.layers, { element: layer, coverage }] }
        : { overflow: s.overflow + 1 },
    );
    const changed = () => layerState.setState({});
    const resize =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(changed);
    resize?.observe(layer);
    const mutation = new MutationObserver(changed);
    mutation.observe(layer, {
      attributes: true,
      attributeFilter: ["hidden", "open", "style", "class"],
    });
    return () => {
      resize?.disconnect();
      mutation.disconnect();
      layerState.setState((s) =>
        admitted
          ? { layers: s.layers.filter((item) => item.element !== layer) }
          : { overflow: s.overflow - 1 },
      );
    };
  }, [ref, open, portalRoot, coverage]);
}
