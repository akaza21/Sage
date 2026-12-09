import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { isNativePageDragCovered } from "../ui/nativePageLayers";
import { WorkbenchSidebarSplitter } from "./WorkbenchSidebarSplitter";
import { resizeWorkbenchSidebar } from "./workbenchSidebarResize";

const WIDTH = { defaultWidth: 360, minWidth: 280, maxWidth: 720 };

describe("WorkbenchSidebarSplitter", () => {
  it("keeps the trailing artifact splitter semantic without synthetic hit-target metadata", () => {
    render(
      <WorkbenchSidebarSplitter
        ariaLabel="Resize files & preview"
        side="trailing"
        value={360}
        width={{ defaultWidth: 360, minWidth: 280, maxWidth: 720 }}
        onChange={vi.fn()}
      />,
    );

    const splitter = screen.getByRole("separator", {
      name: "Resize files & preview",
    });
    expect(splitter).toHaveClass("workbench-sidebar-splitter--trailing");
    expect(splitter).toHaveAttribute("aria-orientation", "vertical");
    expect(splitter).toHaveAttribute("aria-valuemin", "280");
    expect(splitter).toHaveAttribute("aria-valuemax", "720");
    expect(splitter).not.toHaveAttribute("data-hit-target");
  });

  it("retains trailing keyboard width semantics", () => {
    const onChange = vi.fn();
    render(
      <WorkbenchSidebarSplitter
        ariaLabel="Resize files & preview"
        side="trailing"
        value={360}
        width={{ defaultWidth: 360, minWidth: 280, maxWidth: 720 }}
        onChange={onChange}
      />,
    );

    const splitter = screen.getByRole("separator", {
      name: "Resize files & preview",
    });
    fireEvent.keyDown(splitter, { key: "ArrowLeft" });
    fireEvent.keyDown(splitter, { key: "ArrowRight" });
    expect(onChange.mock.calls).toEqual([
      [
        resizeWorkbenchSidebar(WIDTH, {
          currentWidth: 360,
          key: "ArrowRight",
          shiftKey: false,
        }),
      ],
      [
        resizeWorkbenchSidebar(WIDTH, {
          currentWidth: 360,
          key: "ArrowLeft",
          shiftKey: false,
        }),
      ],
    ]);
    expect(onChange.mock.calls[0][0]).toBeGreaterThan(360);
  });

  it("measures the pointer from the near edge of the parent", () => {
    const onChange = vi.fn();
    const renderSide = (side: "leading" | "trailing") =>
      render(
        <div data-testid={side}>
          <WorkbenchSidebarSplitter
            ariaLabel={side}
            side={side}
            value={360}
            width={WIDTH}
            pointerOffsetAdjustment={side === "leading" ? 40 : 0}
            onChange={onChange}
          />
        </div>,
      );
    renderSide("leading");
    renderSide("trailing");
    for (const side of ["leading", "trailing"]) {
      vi.spyOn(
        screen.getByTestId(side),
        "getBoundingClientRect",
      ).mockReturnValue({ left: 100, right: 1100 } as DOMRect);
    }

    fireEvent.pointerDown(screen.getByRole("separator", { name: "leading" }), {
      clientX: 500,
    });
    fireEvent.pointerDown(screen.getByRole("separator", { name: "trailing" }), {
      clientX: 500,
    });
    expect(onChange.mock.calls).toEqual([
      [resizeWorkbenchSidebar(WIDTH, { pointerOffset: 500 - 100 - 40 })],
      [resizeWorkbenchSidebar(WIDTH, { pointerOffset: 1100 - 500 })],
    ]);
  });

  it("captures bounds once, coalesces onPreview per animation frame, covers native pages during drag, and commits onChange once on pointerUp", () => {
    const onPreview = vi.fn();
    const onChange = vi.fn();
    const pendingFrames: FrameRequestCallback[] = [];
    const rafSpy = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation((cb) => {
        pendingFrames.push(cb);
        return pendingFrames.length;
      });
    const cancelSpy = vi
      .spyOn(window, "cancelAnimationFrame")
      .mockImplementation(() => undefined);
    try {
      render(
        <div data-testid="drag-host">
          <WorkbenchSidebarSplitter
            ariaLabel="Resize rail"
            side="leading"
            value={360}
            width={WIDTH}
            onPreview={onPreview}
            onChange={onChange}
          />
        </div>,
      );
      const rectSpy = vi
        .spyOn(screen.getByTestId("drag-host"), "getBoundingClientRect")
        .mockReturnValue({ left: 0, right: 1200 } as DOMRect);

      const splitter = screen.getByRole("separator", { name: "Resize rail" });
      expect(isNativePageDragCovered()).toBe(false);
      expect(splitter).not.toHaveClass("workbench-sidebar-splitter--active");
      fireEvent.pointerDown(splitter, { pointerId: 1, clientX: 380 });
      expect(isNativePageDragCovered()).toBe(true);
      expect(splitter).toHaveClass("workbench-sidebar-splitter--active");
      expect(onPreview).toHaveBeenCalledTimes(1);
      expect(onPreview).toHaveBeenLastCalledWith(380, splitter);
      fireEvent.pointerMove(splitter, { pointerId: 1, clientX: 420 });
      fireEvent.pointerMove(splitter, { pointerId: 1, clientX: 460 });
      expect(rectSpy).toHaveBeenCalledTimes(1);
      expect(onPreview).toHaveBeenCalledTimes(1);
      expect(pendingFrames).toHaveLength(1);
      act(() => pendingFrames.shift()?.(16));
      expect(onPreview).toHaveBeenCalledTimes(2);
      expect(onPreview).toHaveBeenLastCalledWith(460, splitter);
      expect(onChange).not.toHaveBeenCalled();

      fireEvent.pointerUp(splitter, { pointerId: 1, clientX: 460 });
      expect(isNativePageDragCovered()).toBe(false);
      expect(splitter).not.toHaveClass("workbench-sidebar-splitter--active");
      expect(onChange).toHaveBeenCalledTimes(1);
      expect(onChange).toHaveBeenCalledWith(460);
    } finally {
      rafSpy.mockRestore();
      cancelSpy.mockRestore();
    }
  });
});
