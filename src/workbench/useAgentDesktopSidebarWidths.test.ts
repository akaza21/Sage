import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useAgentDesktopSidebarWidths } from "./useAgentDesktopSidebarWidths";

const INITIAL_WIDTH = window.innerWidth;

afterEach(() => {
  vi.unstubAllGlobals();
  Object.defineProperty(window, "innerWidth", {
    configurable: true,
    value: INITIAL_WIDTH,
  });
});

describe("useAgentDesktopSidebarWidths", () => {
  it("coalesces rapid window resize events to one state update per animation frame", () => {
    const frames = new Map<number, FrameRequestCallback>();
    let nextId = 0;
    const raf = vi.fn((cb: FrameRequestCallback) => {
      const id = ++nextId;
      frames.set(id, cb);
      return id;
    });
    const cancel = vi.fn((id: number) => {
      frames.delete(id);
    });
    vi.stubGlobal("requestAnimationFrame", raf);
    vi.stubGlobal("cancelAnimationFrame", cancel);

    Object.defineProperty(window, "innerWidth", {
      configurable: true,
      value: 1400,
    });
    let renders = 0;
    const { result, unmount } = renderHook(() => {
      renders += 1;
      return useAgentDesktopSidebarWidths(true);
    });
    const initialRenders = renders;

    act(() => {
      for (const width of [1350, 1300, 1250, 1180, 1020]) {
        Object.defineProperty(window, "innerWidth", {
          configurable: true,
          value: width,
        });
        window.dispatchEvent(new Event("resize"));
      }
    });
    expect(raf).toHaveBeenCalledTimes(1);
    expect(renders).toBe(initialRenders);

    act(() => {
      for (const [id, cb] of [...frames]) {
        frames.delete(id);
        cb(16);
      }
    });
    expect(renders).toBe(initialRenders + 1);
    expect(result.current.layout.gridTemplateColumns).toBeTruthy();

    // Pending rAF is cancelled on unmount.
    act(() => {
      Object.defineProperty(window, "innerWidth", {
        configurable: true,
        value: 960,
      });
      window.dispatchEvent(new Event("resize"));
    });
    expect(raf).toHaveBeenCalledTimes(2);
    unmount();
    expect(cancel).toHaveBeenCalledWith(2);
    expect(frames.size).toBe(0);
  });
});
