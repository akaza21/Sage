import { useEffect, useRef } from "react";
import { Splitter } from "../ui/Splitter";
import { beginNativePageDragCover } from "../ui/nativePageLayers";
import {
  type WorkbenchSidebarWidth,
  resizeWorkbenchSidebar,
} from "./workbenchSidebarResize";

export function WorkbenchSidebarSplitter({
  ariaLabel,
  side,
  value,
  width,
  pointerOffsetAdjustment = 0,
  onPreview,
  onChange,
}: {
  ariaLabel: string;
  side: "leading" | "trailing";
  value: number;
  width: WorkbenchSidebarWidth;
  pointerOffsetAdjustment?: number;
  onPreview?: (next: number, splitter: HTMLDivElement) => void;
  onChange: (next: number) => void;
}) {
  const drag = useRef<{
    d: { next: number; splitter: HTMLDivElement } | null;
    b: { left: number; right: number } | null;
    r: number | null;
    c: (() => void) | null;
  }>({ d: null, b: null, r: null, c: null });

  const stop = () => {
    const s = drag.current;
    if (s.r !== null) cancelAnimationFrame(s.r);
    s.r = null;
    s.b = null;
    s.c?.();
    s.c = null;
  };

  useEffect(() => stop, []);

  const apply = (next: number, splitter: HTMLDivElement) => {
    splitter.setAttribute("aria-valuenow", String(next));
    onPreview?.(next, splitter);
  };

  return (
    <Splitter
      ariaLabel={ariaLabel}
      className={`workbench-sidebar-splitter workbench-sidebar-splitter--${side}`}
      activeClassName="workbench-sidebar-splitter--active"
      value={value}
      min={width.minWidth}
      max={width.maxWidth}
      onPointerResize={(clientX, splitter) => {
        const s = drag.current;
        const first = !s.b;
        if (first) {
          const rect = splitter.parentElement?.getBoundingClientRect();
          if (!rect) return;
          s.b = { left: rect.left, right: rect.right };
          s.c ??= beginNativePageDragCover();
        }
        const next = resizeWorkbenchSidebar(width, {
          pointerOffset:
            side === "leading"
              ? clientX - s.b!.left - pointerOffsetAdjustment
              : s.b!.right - clientX,
        });
        if (!onPreview) return onChange(next);
        s.d = { next, splitter };
        if (first) return apply(next, splitter);
        s.r ??= requestAnimationFrame(() => {
          s.r = null;
          if (s.d) apply(s.d.next, s.d.splitter);
        });
      }}
      onPointerResizeEnd={() => {
        const s = drag.current;
        const d = s.d;
        s.d = null;
        if (d) {
          apply(d.next, d.splitter);
          onChange(d.next);
        }
        stop();
      }}
      onKeyResize={(key, shiftKey) => {
        onChange(
          resizeWorkbenchSidebar(width, {
            currentWidth: value,
            // A trailing sidebar grows towards the left.
            key:
              side === "leading"
                ? key
                : key === "ArrowLeft"
                  ? "ArrowRight"
                  : key === "ArrowRight"
                    ? "ArrowLeft"
                    : key,
            shiftKey,
          }),
        );
      }}
    />
  );
}
