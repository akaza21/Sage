import { act, fireEvent, render } from "@testing-library/react";
import { Activity, useRef } from "react";
import { describe, expect, it, vi } from "vitest";

import { isNativePageDragCovered } from "./nativePageLayers";
import {
  beginResize,
  isResizing,
  observeResizeSettled,
  onResizeSettled,
  useEnterMotion,
} from "./resizeSession";

describe("resizeSession", () => {
  it("mounts a single fixed drag shield, marks only .workbench__body, covers native pages, and flushes settled listeners once", () => {
    const view = render(
      <div className="workbench">
        <div className="workbench__body" data-testid="body" />
      </div>,
    );
    const body = view.getByTestId("body");
    const onSettled = vi.fn();
    const unsub = onResizeSettled(onSettled);

    try {
      expect(isResizing()).toBe(false);
      expect(isNativePageDragCovered()).toBe(false);
      expect(document.querySelector(".sage-resize-shield")).toBeNull();

      const endOuter = beginResize("col-resize");
      const endInner = beginResize("ew-resize");
      expect(isResizing()).toBe(true);
      expect(isNativePageDragCovered()).toBe(true);
      expect(document.documentElement.dataset.resizing).toBeUndefined();
      expect(body.dataset.resizing).toBe("true");
      expect(document.querySelectorAll(".sage-resize-shield")).toHaveLength(1);
      expect(
        document.querySelector<HTMLElement>(".sage-resize-shield")?.style
          .cursor,
      ).toBe("ew-resize");

      endInner();
      expect(isResizing()).toBe(true);
      expect(onSettled).not.toHaveBeenCalled();

      endOuter();
      endOuter(); // Idempotent double-release
      expect(isResizing()).toBe(false);
      expect(isNativePageDragCovered()).toBe(false);
      expect(body.dataset.resizing).toBeUndefined();
      expect(document.querySelector(".sage-resize-shield")).toBeNull();
      expect(onSettled).toHaveBeenCalledTimes(1);
    } finally {
      unsub();
    }
  });

  it("plays useEnterMotion only on real open transitions and clears data-entering on animationend", () => {
    function Panel({ open, tick }: { open: boolean; tick: number }) {
      const ref = useRef<HTMLDivElement>(null);
      useEnterMotion(ref, open);
      return <div ref={ref} data-testid="panel" data-tick={tick} />;
    }

    const view = render(<Panel open={false} tick={0} />);
    const panel = view.getByTestId("panel");
    expect(panel.dataset.entering).toBeUndefined();

    view.rerender(<Panel open={true} tick={1} />);
    expect(panel.dataset.entering).toBe("true");

    act(() => {
      fireEvent.animationEnd(panel);
    });
    expect(panel.dataset.entering).toBeUndefined();

    // Unrelated rerender / Activity re-show while already open must not replay.
    view.rerender(<Panel open={true} tick={2} />);
    expect(panel.dataset.entering).toBeUndefined();

    // Closing then reopening plays again.
    view.rerender(<Panel open={false} tick={3} />);
    view.rerender(<Panel open={true} tick={4} />);
    expect(panel.dataset.entering).toBe("true");
  });

  it("clears data-entering via subtree getAnimations for child-only animations, ignores infinite animations, clears empty animations, and does not replay across Activity hide/show", async () => {
    const rafQueue: FrameRequestCallback[] = [];
    const rafSpy = vi
      .spyOn(globalThis, "requestAnimationFrame")
      .mockImplementation((cb) => {
        rafQueue.push(cb);
        return rafQueue.length;
      });
    const cafSpy = vi
      .spyOn(globalThis, "cancelAnimationFrame")
      .mockImplementation(() => {});

    let resolveChild!: () => void;
    const childFinished = new Promise<Animation>((resolve) => {
      resolveChild = () => resolve({} as Animation);
    });
    const childAnim = {
      playState: "running",
      effect: { getTiming: () => ({ iterations: 1 }) },
      finished: childFinished,
    } as unknown as Animation;
    const infiniteAnim = {
      playState: "running",
      effect: { getTiming: () => ({ iterations: Infinity }) },
      finished: new Promise<Animation>(() => {}),
    } as unknown as Animation;

    let returnedAnims: Animation[] = [childAnim, infiniteAnim];
    const getAnimations = vi.fn(() => returnedAnims);

    function Sidebar({ open }: { open: boolean }) {
      const ref = useRef<HTMLDivElement>(null);
      useEnterMotion(ref, open);
      return (
        <div
          ref={(node) => {
            ref.current = node;
            if (node) {
              Object.defineProperty(node, "getAnimations", {
                configurable: true,
                value: getAnimations,
              });
            }
          }}
          data-testid="sidebar"
        >
          <div data-testid="child" />
        </div>
      );
    }

    try {
      const view = render(
        <Activity mode="visible">
          <Sidebar open={true} />
        </Activity>,
      );
      const sidebar = view.getByTestId("sidebar");
      expect(sidebar.dataset.entering).toBe("true");

      // Run rAF: child animation + infinite spinner are active.
      act(() => {
        rafQueue.shift()?.(16);
      });
      expect(getAnimations).toHaveBeenCalledWith({ subtree: true });
      expect(sidebar.dataset.entering).toBe("true");

      // Resolving only the finite child animation clears data-entering.
      await act(async () => {
        resolveChild();
        await Promise.resolve();
      });
      expect(sidebar.dataset.entering).toBeUndefined();

      // Hide and re-show via <Activity>: must NOT replay data-entering.
      view.rerender(
        <Activity mode="hidden">
          <Sidebar open={true} />
        </Activity>,
      );
      view.rerender(
        <Activity mode="visible">
          <Sidebar open={true} />
        </Activity>,
      );
      expect(sidebar.dataset.entering).toBeUndefined();

      // Reopen when no animation runs (e.g. .browser-surface suppression):
      // rAF clears data-entering immediately instead of leaving it stuck.
      returnedAnims = [];
      view.rerender(
        <Activity mode="visible">
          <Sidebar open={false} />
        </Activity>,
      );
      view.rerender(
        <Activity mode="visible">
          <Sidebar open={true} />
        </Activity>,
      );
      expect(sidebar.dataset.entering).toBe("true");
      act(() => {
        rafQueue.shift()?.(32);
      });
      expect(sidebar.dataset.entering).toBeUndefined();

      // Activity hide mid-animation cleans up data-entering immediately.
      returnedAnims = [infiniteAnim];
      view.rerender(
        <Activity mode="visible">
          <Sidebar open={false} />
        </Activity>,
      );
      view.rerender(
        <Activity mode="visible">
          <Sidebar open={true} />
        </Activity>,
      );
      expect(sidebar.dataset.entering).toBe("true");
      view.rerender(
        <Activity mode="hidden">
          <Sidebar open={true} />
        </Activity>,
      );
      expect(sidebar.dataset.entering).toBeUndefined();
      view.rerender(
        <Activity mode="visible">
          <Sidebar open={true} />
        </Activity>,
      );
      expect(sidebar.dataset.entering).toBeUndefined();
    } finally {
      rafSpy.mockRestore();
      cafSpy.mockRestore();
    }
  });

  it("defers observeResizeSettled callbacks during active resize and flushes once on settle", () => {
    const callbacks: ResizeObserverCallback[] = [];
    const OriginalResizeObserver = globalThis.ResizeObserver;
    class FakeResizeObserver {
      constructor(cb: ResizeObserverCallback) {
        callbacks.push(cb);
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    }
    globalThis.ResizeObserver =
      FakeResizeObserver as unknown as typeof ResizeObserver;
    const onResize = vi.fn();
    const target = document.createElement("div");
    const disconnect = observeResizeSettled(target, onResize);
    try {
      const trigger = () =>
        callbacks.forEach((cb) => cb([], {} as ResizeObserver));
      trigger();
      expect(onResize).toHaveBeenCalledTimes(1);

      const end = beginResize();
      trigger();
      trigger();
      trigger();
      expect(onResize).toHaveBeenCalledTimes(1);

      end();
      expect(onResize).toHaveBeenCalledTimes(2);
    } finally {
      disconnect();
      globalThis.ResizeObserver = OriginalResizeObserver;
    }
  });
});
