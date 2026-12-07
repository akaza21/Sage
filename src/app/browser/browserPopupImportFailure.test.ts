import { afterEach, expect, it, vi } from "vitest";
import { createBrowserSlice } from "../../features/browser/state/browserSlice";
import {
  createNativeEventMock,
  createNativeInvokeMock,
} from "../../test/__tests__/tauri";
const native = vi.hoisted(() => ({
  browserPopupPending: vi.fn(async () => []),
  browserPopupAbandon: vi.fn(async () => undefined),
}));
const events = createNativeEventMock();
const nativeInvokeMock = createNativeInvokeMock();
vi.mock("@tauri-apps/api/event", () => ({
  listen: (...args: Parameters<typeof events.listen>) => events.listen(...args),
}));
vi.mock("../../ports/nativeInvoke", () => ({
  isTauriRuntime: () => nativeInvokeMock.isTauriRuntime(),
}));
vi.mock("../../ports/nativeBrowserPort", () => native);
vi.mock("./browserPopupNative", () => {
  throw new Error("chunk unavailable");
});
afterEach(() => window.dispatchEvent(new Event("pagehide")));
it("abandons the exact hidden native child when its adoption module cannot load", async () => {
  const set = vi.fn();
  createBrowserSlice(
    set,
    (() => ({})) as never,
    { subscribe: vi.fn() } as never,
  );
  await vi.waitFor(() => expect(events.listen).toHaveBeenCalled());
  const popup = {
    id: 9,
    openerTabId: "opener",
    nativeTabId: "hidden-child",
    url: "about:blank",
  };
  const listener = events.listen.mock.calls.find(
    (call) => call[0] === "browser:popup-request",
  )?.[1] as unknown as (event: { payload: typeof popup }) => void;
  listener({ payload: popup });
  await vi.waitFor(() =>
    expect(native.browserPopupAbandon).toHaveBeenCalledWith(
      9,
      "opener",
      "hidden-child",
    ),
  );
  expect(set).toHaveBeenCalledWith({
    error: "Could not open the browser popup. Try again.",
  });
});
