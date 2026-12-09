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
    d: number | null;
    b: DOMRect | null;
    c: (() => void) | null;
  }>({ d: null, b: null, c: null });

  const stop = () => {
    const s = drag.current;
    s.b = null;
    s.c?.();
    s.c = null;
  };

  useEffect(() => stop, []);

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
        const rect = (s.b ??=
          splitter.parentElement?.getBoundingClientRect() ?? null);
        if (!rect) return;
        s.c ??= beginNativePageDragCover();
        const next = resizeWorkbenchSidebar(width, {
          pointerOffset:
            side === "leading"
              ? clientX - rect.left - pointerOffsetAdjustment
              : rect.right - clientX,
        });
        if (!onPreview) return onChange(next);
        s.d = next;
        splitter.setAttribute("aria-valuenow", String(next));
        onPreview(next, splitter);
      }}
      onPointerResizeEnd={() => {
        const d = drag.current.d;
        drag.current.d = null;
        if (d !== null) onChange(d);
        stop();
      }}
      onKeyResize={(key, shiftKey) =>
        onChange(
          resizeWorkbenchSidebar(width, {
            currentWidth: value,
            key:
              side === "trailing" && key === "ArrowLeft"
                ? "ArrowRight"
                : side === "trailing" && key === "ArrowRight"
                  ? "ArrowLeft"
                  : key,
            shiftKey,
          }),
        )
      }
    />
  );
}
