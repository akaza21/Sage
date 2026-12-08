import { render, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  coverBrowser,
  hideBrowser,
  positionBrowser,
} from "../../ports/nativeBrowserPort";
import {
  beginNativePageDragCover,
  nativePageOverlapped,
  useNativePageLayer,
} from "../../ui/nativePageLayers";
import { syncWorkbenchWindowMode } from "../../shared/state/workbenchWindowMode";
import { ProjectChatHoverCard } from "../../shell/navigation/ProjectChatHoverCard";
import QuickOpen from "../quickOpen/QuickOpen";
import { useBrowserPlacement } from "./useBrowserPlacement";

vi.mock("../../ports/nativeBrowserPort", () => ({
  coverBrowser: vi.fn(() => Promise.resolve()),
  hideBrowser: vi.fn(() => Promise.resolve()),
  positionBrowser: vi.fn(() => Promise.resolve()),
}));

type Query = {
  media: string;
  listeners: Set<() => void>;
};

let queries: Query[] = [];

function resolutionQuery(media: string) {
  const query: Query = { media, listeners: new Set() };
  queries.push(query);
  return {
    media,
    addEventListener: (_type: string, listener: () => void) =>
      query.listeners.add(listener),
    removeEventListener: (_type: string, listener: () => void) =>
      query.listeners.delete(listener),
  };
}

function setDevicePixelRatio(ratio: number) {
  Object.defineProperty(window, "devicePixelRatio", {
    configurable: true,
    value: ratio,
  });
}

function placeFrame() {
  const frame = document.createElement("div");
  frame.getBoundingClientRect = () => new DOMRect(10, 20, 300, 200);
  document.body.append(frame);
  return { current: frame };
}

beforeEach(() => {
  queries = [];
  setDevicePixelRatio(1);
  vi.stubGlobal("matchMedia", vi.fn(resolutionQuery));
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    callback(0);
    return 1;
  });
});

afterEach(() => {
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  vi.mocked(positionBrowser).mockClear();
});

describe("useBrowserPlacement", () => {
  it("places the page again when the display scale changes", async () => {
    const frame = placeFrame();
    renderHook(() =>
      useBrowserPlacement("browser-1", frame, { current: null }, vi.fn()),
    );
    expect(positionBrowser).toHaveBeenCalledTimes(1);
    expect(queries.map((query) => query.media)).toEqual([
      "(resolution: 1dppx)",
    ]);

    setDevicePixelRatio(2);
    for (const listener of [...queries[0].listeners]) listener();

    await waitFor(() => expect(positionBrowser).toHaveBeenCalledTimes(2));
    expect(positionBrowser).toHaveBeenLastCalledWith("browser-1", {
      x: 10,
      y: 20,
      width: 300,
      height: 200,
    });
    expect(queries.map((query) => query.media)).toEqual([
      "(resolution: 1dppx)",
      "(resolution: 2dppx)",
    ]);
    expect(queries[0].listeners.size).toBe(0);
    expect(queries[1].listeners.size).toBe(1);
  });

  it("stops watching the display scale once unmounted", () => {
    const { unmount } = renderHook(() =>
      useBrowserPlacement(
        "browser-1",
        placeFrame(),
        { current: null },
        vi.fn(),
      ),
    );
    unmount();
    expect(queries.every((query) => query.listeners.size === 0)).toBe(true);
  });

  it("retains a cover snapshot while overlapped and clears it when revealed", async () => {
    vi.mocked(coverBrowser).mockResolvedValueOnce(
      "data:image/jpeg;base64,/9j/4AAQ",
    );
    const frame = placeFrame();
    const surface = { current: null };
    const onError = vi.fn();
    const modal = document.createElement("div");
    modal.getBoundingClientRect = () => new DOMRect(0, 0, 400, 300);
    document.body.append(modal);
    const modalRef = { current: modal };

    const { result, rerender } = renderHook(
      ({ overlapped }: { overlapped: boolean }) => {
        useNativePageLayer(modalRef, { open: overlapped });
        return useBrowserPlacement("browser-1", frame, surface, onError);
      },
      { initialProps: { overlapped: false } },
    );
    expect(result.current).toBeNull();

    rerender({ overlapped: true });
    await waitFor(() =>
      expect(result.current).toBe("data:image/jpeg;base64,/9j/4AAQ"),
    );

    rerender({ overlapped: false });
    await waitFor(() => expect(result.current).toBeNull());
  });

  it("clears a transient placement error once a subsequent placement succeeds without clearing unrelated errors", async () => {
    vi.mocked(positionBrowser)
      .mockRejectedValueOnce("browser tab unavailable")
      .mockResolvedValueOnce(undefined);
    const frame = placeFrame();
    const onError = vi.fn();
    renderHook(() =>
      useBrowserPlacement("browser-1", frame, { current: null }, onError),
    );
    await waitFor(() =>
      expect(onError).toHaveBeenCalledWith("browser tab unavailable"),
    );

    setDevicePixelRatio(2);
    for (const listener of [...queries[0].listeners]) listener();
    await waitFor(() => expect(onError).toHaveBeenLastCalledWith(null));

    // A later successful placement with no prior placement error does not call onError(null).
    onError.mockClear();
    setDevicePixelRatio(1);
    for (const listener of [...queries[1].listeners]) listener();
    await waitFor(() => expect(positionBrowser).toHaveBeenCalledTimes(3));
    expect(onError).not.toHaveBeenCalled();
  });

  it("serializes hide before re-show across Editor/Agent mode transitions and clears stale cover snapshot", async () => {
    const order: string[] = [];
    let releaseHide!: () => void;
    vi.mocked(hideBrowser).mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          order.push("hide:start");
          releaseHide = () => {
            order.push("hide:end");
            resolve();
          };
        }),
    );
    vi.mocked(positionBrowser).mockImplementation(async () => {
      order.push("position");
    });
    const frame = placeFrame();
    const { unmount } = renderHook(() =>
      useBrowserPlacement("browser-seq", frame, { current: null }, vi.fn()),
    );
    await waitFor(() => expect(order).toEqual(["position"]));

    // Leaving Agent mode starts hideBrowser; returning before hide finishes
    // must wait for hide to complete before positioning the live webview.
    unmount();
    expect(order).toEqual(["position", "hide:start"]);

    renderHook(() =>
      useBrowserPlacement("browser-seq", frame, { current: null }, vi.fn()),
    );
    await new Promise((r) => setTimeout(r, 20));
    expect(order).toEqual(["position", "hide:start"]);

    releaseHide();
    await waitFor(() =>
      expect(order).toEqual(["position", "hide:start", "hide:end", "position"]),
    );
  });

  it("hides synchronously on Editor mode switch and keeps cover snapshot visible until positionBrowser resolves", async () => {
    syncWorkbenchWindowMode("agent");
    vi.mocked(coverBrowser).mockResolvedValueOnce(
      "data:image/jpeg;base64,/9j/4AAQ",
    );
    let resolvePosition!: () => void;
    vi.mocked(positionBrowser)
      .mockResolvedValueOnce(undefined)
      .mockImplementationOnce(
        () =>
          new Promise<void>((resolve) => {
            resolvePosition = resolve;
          }),
      );
    vi.mocked(hideBrowser).mockClear();
    const frame = placeFrame();
    const surface = { current: null };
    const onError = vi.fn();
    const modal = document.createElement("div");
    modal.getBoundingClientRect = () => new DOMRect(0, 0, 400, 300);
    document.body.append(modal);
    const modalRef = { current: modal };

    const { result, rerender } = renderHook(
      ({ overlapped }: { overlapped: boolean }) => {
        useNativePageLayer(modalRef, { open: overlapped });
        return useBrowserPlacement(
          "browser-cover-hold",
          frame,
          surface,
          onError,
        );
      },
      { initialProps: { overlapped: false } },
    );

    rerender({ overlapped: true });
    await waitFor(() =>
      expect(result.current).toBe("data:image/jpeg;base64,/9j/4AAQ"),
    );

    // Returning to visible must hold the cover snapshot until positionBrowser resolves.
    rerender({ overlapped: false });
    expect(result.current).toBe("data:image/jpeg;base64,/9j/4AAQ");
    resolvePosition();
    await waitFor(() => expect(result.current).toBeNull());

    // Leaving Agent mode hides the native browser synchronously before mode change commits.
    syncWorkbenchWindowMode("editor");
    expect(hideBrowser).toHaveBeenCalledWith("browser-cover-hold");
    syncWorkbenchWindowMode("agent");
  });

  it("registers QuickOpen and ProjectChatHoverCard as native page layers", () => {
    const page = new DOMRect(100, 100, 400, 300);
    expect(nativePageOverlapped(page)).toBe(false);

    const quickOpen = render(<QuickOpen onClose={vi.fn()} />);
    expect(nativePageOverlapped(page)).toBe(true);
    quickOpen.unmount();
    expect(nativePageOverlapped(page)).toBe(false);

    const hover = render(
      <ProjectChatHoverCard
        row={new DOMRect(0, 100, 120, 32)}
        title="Hovered chat"
      />,
    );
    const card = document.body.querySelector(".agent-rail-hover-card")!;
    card.getBoundingClientRect = () => new DOMRect(120, 100, 288, 72);
    expect(nativePageOverlapped(page)).toBe(true);
    hover.unmount();
    expect(nativePageOverlapped(page)).toBe(false);
  });

  it("covers browser during splitter drag and re-places once on release while coalescing in-flight positionBrowser calls", async () => {
    vi.mocked(coverBrowser).mockResolvedValue(
      "data:image/jpeg;base64,/9j/4AAQ",
    );
    let releaseFirstPos!: () => void;
    vi.mocked(positionBrowser)
      .mockResolvedValueOnce(undefined)
      .mockImplementationOnce(
        () =>
          new Promise<void>((resolve) => {
            releaseFirstPos = resolve;
          }),
      )
      .mockResolvedValue(undefined);
    const frame = placeFrame();
    const surface = { current: null };
    const onError = vi.fn();
    const { unmount } = renderHook(() =>
      useBrowserPlacement("browser-drag", frame, surface, onError),
    );
    await waitFor(() => expect(positionBrowser).toHaveBeenCalledTimes(1));

    const endDrag = beginNativePageDragCover();
    await waitFor(() =>
      expect(coverBrowser).toHaveBeenCalledWith("browser-drag"),
    );
    // Geometry updates during drag must NOT send positionBrowser IPC.
    frame.current!.getBoundingClientRect = () => new DOMRect(40, 60, 500, 400);
    window.dispatchEvent(new Event("resize"));
    await new Promise((r) => setTimeout(r, 25));
    expect(positionBrowser).toHaveBeenCalledTimes(1);

    // Releasing the drag places the browser once at the final width.
    endDrag();
    await waitFor(() => expect(positionBrowser).toHaveBeenCalledTimes(2));

    // While call #2 is still in flight, two rapid resizes coalesce to one trailing call (#3).
    frame.current!.getBoundingClientRect = () => new DOMRect(40, 60, 520, 400);
    window.dispatchEvent(new Event("resize"));
    await new Promise((r) => setTimeout(r, 25));
    frame.current!.getBoundingClientRect = () => new DOMRect(40, 60, 560, 400);
    window.dispatchEvent(new Event("resize"));
    await new Promise((r) => setTimeout(r, 25));
    expect(positionBrowser).toHaveBeenCalledTimes(2);

    releaseFirstPos();
    await waitFor(() => expect(positionBrowser).toHaveBeenCalledTimes(3));
    expect(vi.mocked(positionBrowser).mock.calls[2]?.[1]).toMatchObject({
      width: 560,
    });
    unmount();
  });
});
