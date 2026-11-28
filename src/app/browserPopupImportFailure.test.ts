import { afterEach, expect, it, vi } from "vitest";
import { fakeNativeEachTest } from "../test/fakeNative";
import { createBrowserSlice } from "./browserSlice";

const native = fakeNativeEachTest();
// The lazy adoption chunk fails to load (a chunk edge, not our logic).
vi.mock("./browserPopupNative", () => {
  throw new Error("chunk unavailable");
});
afterEach(() => window.dispatchEvent(new Event("pagehide")));
it("abandons the exact hidden native child when its adoption module cannot load", async () => {
  native.handle("browser_popup_pending", () => []);
  native.handle("browser_popup_abandon", () => null);
  const set = vi.fn();
  createBrowserSlice(
    set,
    (() => ({})) as never,
    { subscribe: vi.fn() } as never,
  );
  await vi.waitFor(() =>
    expect(native.listeners("browser:popup-request")).toBe(1),
  );
  native.emit("browser:popup-request", {
    id: 9,
    openerTabId: "opener",
    nativeTabId: "hidden-child",
    url: "about:blank",
  });
  await vi.waitFor(() =>
    expect(native.argsOf("browser_popup_abandon")).toEqual([
      { intentId: 9, openerTabId: "opener", tabId: "hidden-child" },
    ]),
  );
  expect(set).toHaveBeenCalledWith({
    error: "Could not open the browser popup. Try again.",
  });
});
