import {
  useEffect,
  useRef,
  type KeyboardEvent,
  type PointerEvent,
} from "react";
import { beginResize } from "./resizeSession";

export type SplitterKey = "ArrowLeft" | "ArrowRight" | "Home" | "End";
const SPLITTER_KEYS = ["ArrowLeft", "ArrowRight", "Home", "End"];

export function Splitter({
  ariaLabel,
  className,
  activeClassName,
  value,
  min,
  max,
  onPointerResize,
  onPointerResizeEnd,
  onKeyResize,
}: {
  ariaLabel: string;
  className: string;
  activeClassName: string;
  value: number;
  min: number;
  max: number;
  onPointerResize: (clientX: number, splitter: HTMLDivElement) => void;
  onPointerResizeEnd?: (splitter: HTMLDivElement) => void;
  onKeyResize: (key: SplitterKey, large: boolean) => void;
}) {
  const drag = useRef({
    f: 0,
    x: 0,
    el: null as HTMLDivElement | null,
    endRoot: null as (() => void) | null,
  });
  const stop = (commit: boolean, done = !commit) => {
    const d = drag.current;
    cancelAnimationFrame(d.f);
    d.f = 0;
    const el = d.el;
    d.el = null;
    if (commit && el) onPointerResize(d.x, el);
    if (done) {
      d.endRoot?.();
      d.endRoot = null;
    }
  };
  useEffect(() => () => stop(false), []);
  const endResize = (event: PointerEvent<HTMLDivElement>) => {
    if (!drag.current.endRoot) return;
    stop(true, true);
    event.currentTarget.classList.remove(activeClassName);
    onPointerResizeEnd?.(event.currentTarget);
  };
  return (
    <div
      className={className}
      role="separator"
      aria-label={ariaLabel}
      aria-orientation="vertical"
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={value}
      tabIndex={0}
      onKeyDown={(event: KeyboardEvent<HTMLDivElement>) => {
        if (
          !SPLITTER_KEYS.includes(event.key) ||
          event.altKey ||
          event.ctrlKey ||
          event.metaKey
        )
          return;
        event.preventDefault();
        onKeyResize(event.key as SplitterKey, event.shiftKey);
      }}
      onPointerDown={(event: PointerEvent<HTMLDivElement>) => {
        if (event.button !== 0) return;
        event.preventDefault();
        const target = event.currentTarget;
        target.setPointerCapture?.(event.pointerId);
        const d = drag.current;
        d.endRoot ??= beginResize();
        target.classList.add(activeClassName);
        onPointerResize(event.clientX, target);
      }}
      onPointerMove={(event) => {
        const d = drag.current;
        if (!d.endRoot) return;
        d.x = event.clientX;
        d.el = event.currentTarget;
        d.f ||= requestAnimationFrame(() => stop(true));
      }}
      // The browser releases the capture itself after pointerup.
      onPointerUp={endResize}
      onPointerCancel={endResize}
      onLostPointerCapture={endResize}
    />
  );
}
