import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../app/store";
import type { WorkbenchState } from "../app/store";
import { deferred, fakeNativeEachTest } from "../test/fakeNative";
import { ImportSessionDialog } from "./ImportSessionDialog";

const native = fakeNativeEachTest();

const initialState = useWorkbenchStore.getState();

afterEach(() => {
  cleanup();
  useWorkbenchStore.setState(initialState, true);
});

it("closes while the listing is still busy and ignores its late result", async () => {
  const listing = deferred();
  native.handle("list_native_sessions", () => listing.promise);
  const errors = vi.spyOn(console, "error");
  render(<ImportSessionDialog />);
  const dialog = screen.getByRole("dialog", { hidden: true });
  expect(dialog.querySelector("[aria-busy=true]")).not.toBeNull();
  await waitFor(() =>
    expect(native.argsOf("list_native_sessions")).toHaveLength(1),
  );
  fireEvent.keyDown(dialog, { key: "Escape" });
  expect(screen.queryByRole("dialog", { hidden: true })).toBeNull();
  await act(async () =>
    listing.resolve({
      sessions: [{ threadId: "thread-1", title: "Late", updatedAt: 1 }],
      nextCursor: null,
      lister: { sessionId: "session-1", runtimeEpoch: "1" },
    }),
  );
  expect(screen.queryByText("Late")).toBeNull();
  expect(errors).not.toHaveBeenCalled();
});

it("lists only as many sessions as its runtime remembers, each still importable", async () => {
  const lister = { sessionId: "session-1", runtimeEpoch: "1" };
  let page = 0;
  native.handle("list_native_sessions", () => {
    const index = page++;
    return {
      sessions: Array.from({ length: 25 }, (_, row) => ({
        threadId: `thread-${index}-${row}`,
        title: `Session ${index}-${row}`,
        updatedAt: 1,
      })),
      nextCursor: `cursor-${index + 1}`,
      lister,
    };
  });
  native.handle("import_native_session", () => {
    throw { kind: "rejected", message: "Refused" };
  });
  useWorkbenchStore.setState({
    project: { id: "project-1" } as WorkbenchState["project"],
    projectTransitioning: false,
  });
  render(<ImportSessionDialog />);
  await screen.findByText("Session 0-0");
  for (;;) {
    const more = screen.queryByText("Load more");
    if (!more) break;
    await act(async () => fireEvent.click(more));
  }
  // Ten pages fit within the 256 sessions the runtime remembers.
  expect(native.argsOf("list_native_sessions")).toHaveLength(10);
  expect(native.argsOf("list_native_sessions")[1]).toEqual({
    projectId: "project-1",
    cursor: "cursor-1",
    lister,
  });
  expect(
    screen
      .getByRole("dialog", { hidden: true })
      .querySelectorAll(".chat-search-result"),
  ).toHaveLength(250);
  expect(
    screen.getByText("Only the most recently active sessions are listed."),
  ).not.toBeNull();
  await act(async () =>
    fireEvent.click(screen.getByText("Session 0-0").closest("button")!),
  );
  expect(native.argsOf("import_native_session")).toEqual([
    expect.objectContaining({ threadId: "thread-0-0", lister }),
  ]);
});
