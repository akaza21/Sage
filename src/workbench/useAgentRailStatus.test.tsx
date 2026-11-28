import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../app/store";
import { page } from "../features/chat/acp/acpProjection.fixture";
import { ACP_PROJECTION_CHANGED_EVENT } from "../services/acpDesktop";
import { fakeNativeEachTest } from "../test/fakeNative";
import {
  resetAgentRailInteractions,
  useAgentRailInteractions,
} from "./agentRailInteractions";
import { useAgentRailStatus } from "./useAgentRailStatus";

const native = fakeNativeEachTest();
const initial = useWorkbenchStore.getState();
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  resetAgentRailInteractions();
  useWorkbenchStore.setState(initial, true);
});

type Request = { projectId: string; projectGeneration: string; chatId: string };

/** The native `get_acp_chat_status` answer for `chatId` in `state`. */
function status(state: Parameters<typeof page>[0], chatId = "chat-1") {
  const current = page(state);
  return {
    projectId: current.projectId,
    chatId,
    title: current.title,
    latestTurn: current.turns[0],
  };
}

const statusReads = () =>
  native
    .argsOf("get_acp_chat_status")
    .map((args) => (args.request as Request).chatId);

function changed(chatId = "chat-1", projectId = "project-1") {
  native.emit(ACP_PROJECTION_CHANGED_EVENT, {
    projectId,
    chatId,
    sessionId: "session-1",
    projectionRevision: "2",
  });
}

function seed() {
  useWorkbenchStore.setState({
    project: { id: "project-1", name: "Project", roots: [] },
    projectGeneration: 7,
    nativeTransitionEpoch: 3,
    projectTransitioning: false,
    activeTabId: "chat-2",
    tabs: ["chat-1", "chat-2"].map((id, position) => ({
      id,
      position,
      kind: "chat" as const,
      title: "Chat",
      pinned: false,
      dirty: false,
    })),
  });
}

it("updates an unmounted background chat on completion and approval without activating it", async () => {
  seed();
  let state: Parameters<typeof page>[0] = "running";
  native.handle("get_acp_chat_status", ({ request }) =>
    status(state, (request as Request).chatId),
  );
  const hook = renderHook(() => {
    useAgentRailStatus(true);
    return useAgentRailInteractions();
  });
  await waitFor(() =>
    expect(useWorkbenchStore.getState().tabs[0].status).toBe("working"),
  );
  expect(native.argsOf("get_acp_chat_status")[0]).toEqual({
    request: {
      projectId: "project-1",
      projectGeneration: "3",
      chatId: "chat-1",
    },
  });
  state = "waitingApproval";
  act(() => {
    for (let index = 0; index < 100; index += 1) changed();
  });
  await waitFor(() =>
    expect(hook.result.current.attention.get("chat-1")).toBe("approval"),
  );
  // A burst of changes to one chat coalesces into one more read.
  expect(statusReads()).toEqual(["chat-1", "chat-2", "chat-1"]);
  state = "completed";
  act(() => changed());
  await waitFor(() =>
    expect(useWorkbenchStore.getState().tabs[0].status).toBe("complete"),
  );
  expect(hook.result.current.attention.has("chat-1")).toBe(false);
  expect(useWorkbenchStore.getState().activeTabId).toBe("chat-2");
  hook.unmount();
  expect(native.listeners(ACP_PROJECTION_CHANGED_EVENT)).toBe(0);
});

it("discards in-flight status reads across project generations and unsubscribes", async () => {
  seed();
  let resolve: ((value: unknown) => void) | undefined;
  native.handle(
    "get_acp_chat_status",
    () =>
      new Promise((complete) => {
        resolve = complete;
      }),
  );
  const hook = renderHook(() => useAgentRailStatus(true));
  await waitFor(() => expect(resolve).toBeDefined());
  act(() =>
    useWorkbenchStore.setState({
      projectGeneration: 8,
      projectTransitioning: true,
    }),
  );
  await act(async () => resolve?.(status("waitingApproval")));
  expect(useWorkbenchStore.getState().tabs[0].status).toBeUndefined();
  expect(native.listeners(ACP_PROJECTION_CHANGED_EVENT)).toBe(0);
  hook.unmount();
});

it("retains changes arriving during a read and ignores foreign or absent chats", async () => {
  seed();
  useWorkbenchStore.setState({
    tabs: useWorkbenchStore.getState().tabs.slice(0, 1),
  });
  let complete: ((value: unknown) => void) | undefined;
  native.handle("get_acp_chat_status", () =>
    complete
      ? status("completed")
      : new Promise((resolve) => {
          complete = resolve;
        }),
  );
  renderHook(() => useAgentRailStatus(true));
  await waitFor(() => expect(complete).toBeDefined());
  act(() => {
    changed("chat-1", "foreign");
    changed("absent");
    changed();
  });
  await act(async () => complete?.(status("running")));
  await waitFor(() =>
    expect(useWorkbenchStore.getState().tabs[0].status).toBe("complete"),
  );
  expect(statusReads()).toEqual(["chat-1", "chat-1"]);
});

it("disposes a late event subscription without bootstrapping after unmount", async () => {
  seed();
  native.handle("get_acp_chat_status", () => status("running"));
  const hook = renderHook(() => useAgentRailStatus(true));
  hook.unmount();
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
  expect(native.listeners(ACP_PROJECTION_CHANGED_EVENT)).toBe(0);
  expect(statusReads()).toEqual([]);
});

it("reads only bounded status during streaming and sleeps with the hidden rail", async () => {
  seed();
  native.handle("get_acp_chat_status", ({ request }) =>
    status("running", (request as Request).chatId),
  );
  const hook = renderHook(({ visible }) => useAgentRailStatus(visible), {
    initialProps: { visible: false },
  });
  await waitFor(() =>
    expect(native.listeners(ACP_PROJECTION_CHANGED_EVENT)).toBe(1),
  );
  expect(statusReads()).toEqual([]);
  hook.rerender({ visible: true });
  await waitFor(() => expect(statusReads()).toHaveLength(2));
  act(() => {
    for (let index = 0; index < 200; index++) changed();
  });
  await waitFor(() => expect(statusReads()).toHaveLength(3));
  // Status reads only: the rail never loads a transcript page.
  expect(native.argsOf("get_acp_chat_page")).toEqual([]);
  act(() => changed());
  hook.rerender({ visible: false });
  expect(native.listeners(ACP_PROJECTION_CHANGED_EVENT)).toBe(1);
  await new Promise((resolve) => setTimeout(resolve, 100));
  expect(statusReads()).toHaveLength(3);
});

it("resumes the rail without bootstrapping unchanged chats on every visibility flip", async () => {
  seed();
  native.handle("get_acp_chat_status", ({ request }) =>
    status("completed", (request as Request).chatId),
  );
  const hook = renderHook(({ visible }) => useAgentRailStatus(visible), {
    initialProps: { visible: true },
  });
  await waitFor(() => expect(statusReads()).toHaveLength(2));
  hook.rerender({ visible: false });
  hook.rerender({ visible: true });
  await new Promise((resolve) => setTimeout(resolve, 200));
  expect(statusReads()).toHaveLength(2);
});

it("does not drop overflow events or keep polling after a rescan's tabs disappear", async () => {
  vi.useFakeTimers();
  seed();
  const tabs = Array.from({ length: 130 }, (_, index) => ({
    ...useWorkbenchStore.getState().tabs[0],
    id: `chat-${index}`,
  }));
  useWorkbenchStore.setState({ tabs });
  native.handle("get_acp_chat_status", ({ request }) =>
    status("completed", (request as Request).chatId),
  );
  const hook = renderHook(() => useAgentRailStatus(true));
  await act(async () => {});
  await act(async () => vi.advanceTimersByTimeAsync(20000));
  expect(statusReads()).toContain("chat-129");
  expect(vi.getTimerCount()).toBe(0);
  hook.unmount();
  const before = statusReads().length;
  const second = renderHook(() => useAgentRailStatus(true));
  await act(async () => {});
  await act(async () => vi.advanceTimersByTimeAsync(3250));
  act(() => useWorkbenchStore.setState({ tabs: tabs.slice(0, 5) }));
  await act(async () => vi.advanceTimersByTimeAsync(20000));
  expect(statusReads().length).toBeGreaterThan(before);
  expect(vi.getTimerCount()).toBe(0);
  second.unmount();
});
