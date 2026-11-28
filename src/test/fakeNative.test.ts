import { listen } from "@tauri-apps/api/event";
import { expect, it, vi } from "vitest";

import { invokeNative } from "../ports/nativeInvoke";
import { deferred, fakeNativeForTest, type FakeNative } from "./fakeNative";

// Work the first test leaves pending, released while the second test runs.
const pending = deferred();
let releaseListen: () => void = () => undefined;
let earlier: FakeNative | null = null;
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

it("leaves a native reply and a listener registration pending", async () => {
  const native = fakeNativeForTest();
  earlier = native;
  native.handle("get_acp_usage", () => pending.promise);
  // The app would call again, and drop its listener, once these settle.
  void invokeNative("get_acp_usage").then(() => invokeNative("list_harnesses"));
  releaseListen = native.holdListen();
  void listen("late-event", () => undefined).then((unlisten) => unlisten());
  await vi.waitFor(() =>
    expect(native.argsOf("get_acp_usage")).toHaveLength(1),
  );
});

it("never lets work released after its test reach the next test's bridge", async () => {
  const native = fakeNativeForTest();
  const harnesses = vi.fn(() => []);
  native.handle("list_harnesses", harnesses);
  pending.resolve({ usage: null });
  releaseListen();
  await flush();
  await flush();
  expect(native.calls).toEqual([]);
  expect(harnesses).not.toHaveBeenCalled();
  expect(native.listeners("late-event")).toBe(0);
  expect(() => earlier!.emit("late-event", null)).toThrow(
    "fakeNative: used after its test ended",
  );
});
