import { beforeEach, expect, it, vi } from "vitest";

const { invokeNative, isTauriRuntime } = await vi.hoisted(async () =>
  (await import("../test/__tests__/tauri")).createNativeInvokeMock(undefined, {
    runtime: false,
  }),
);
vi.mock("./nativeInvoke", () => ({
  invokeNative,
  isTauriRuntime,
}));

beforeEach(() => {
  invokeNative.mockReset();
  invokeNative.mockResolvedValue({
    hunks: [],
    binary: false,
    truncated: false,
  });
});

it.each(["staged", "unstaged"] as const)(
  "forwards the %s scope to native Git",
  async (scope) => {
    const { createNativeWorkbenchPorts } =
      await import("./nativeWorkbenchPorts");
    const resource = { rootId: "root-a", relativePath: "tracked.txt" };
    await createNativeWorkbenchPorts().repository.getFileDiff(resource, scope);
    expect(invokeNative).toHaveBeenCalledWith("get_file_diff", {
      resource,
      scope,
    });
  },
);

it("preserves the combined diff wire contract for existing callers", async () => {
  const { createNativeWorkbenchPorts } = await import("./nativeWorkbenchPorts");
  const resource = { rootId: "root-a", relativePath: "tracked.txt" };
  await createNativeWorkbenchPorts().repository.getFileDiff(resource);
  expect(invokeNative).toHaveBeenCalledWith("get_file_diff", { resource });
});
