import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../../app/store";
import type {
  AcpChatStatus,
  AcpProjectionChangedEvent,
} from "../../domain/acp";
import { page } from "../../features/chat/acp/acpProjection.fixture";
import { acpDesktop } from "../../services/acpDesktop";
import {
  resetAgentRailInteractions,
  useAgentRailInteractions,
} from "./agentRailInteractions";
import { useAgentRailStatus } from "./useAgentRailStatus";
import { chatTab } from "../../test/__tests__/factories";

const nativeListeners = new Map<string, (e: { payload: unknown }) => void>();
vi.mock("../../ports/desktopRuntime", () => ({
  isTauriRuntime: () => true,
  listenNative: async (name: string, cb: (e: { payload: unknown }) => void) => {
    nativeListeners.set(name, cb);
    return () => {
      nativeListeners.delete(name);
    };
  },
}));
const initial = useWorkbenchStore.getState();
afterEach(() => {
  vi.useRealTimers();
  resetAgentRailInteractions();
  useWorkbenchStore.setState(initial, true);
});

function status(state: Parameters<typeof page>[0]): AcpChatStatus {
  const current = page(state);
  const turn = current.turns[0];
  const railStatus =
    state === "completed"
      ? "complete"
      : state === "failed" || state === "deliveryUnknown"
        ? "failed"
        : state === "interrupted" || state === "cancelled"
          ? "idle"
          : state === "waitingApproval" || state === "waitingUser"
            ? "waiting"
            : "working";
  const attention =
    state === "waitingApproval"
      ? "approval"
      : state === "waitingUser"
        ? "input"
        : undefined;
  return {
    ...current,
    latestTurn: turn,
    rail: {
      status: railStatus,
      ...(attention ? { attention } : {}),
      label: "",
      live: railStatus === "working" || railStatus === "waiting",
    },
  };
}

function seed() {
  useWorkbenchStore.setState({
    project: { id: "project-1", name: "Project", roots: [] },
    projectGeneration: 7,
    nativeTransitionEpoch: 3,
    projectTransitioning: false,
    activeTabId: "chat-2",
    tabs: ["chat-1", "chat-2"].map((id, position) => chatTab({ id, position })),
  });
}

it("batches visible chat status reads and updates an unmounted background chat without activating it", async () => {
  seed();
  let notify!: (event: AcpProjectionChangedEvent) => void;
  const dispose = vi.fn();
  vi.spyOn(acpDesktop, "subscribeProjectionChanges").mockImplementation(
    async (callback) => {
      notify = callback;
      return dispose;
    },
  );
  let current = status("running");
  const load = vi
    .spyOn(acpDesktop, "getChatStatuses")
    .mockImplementation(async (request) =>
      request.chatIds.map((chatId) => ({
        ...current,
        chatId,
      })),
    );
  const hook = renderHook(() => {
    useAgentRailStatus(true);
    return useAgentRailInteractions();
  });
  await waitFor(() =>
    expect(useWorkbenchStore.getState().tabs[0].status).toBe("working"),
  );
  // Both initial chats are fetched in a single batched IPC call.
  expect(load).toHaveBeenCalledTimes(1);
  expect(load).toHaveBeenCalledWith(
    expect.objectContaining({
      projectGeneration: "3",
      chatIds: ["chat-1", "chat-2"],
    }),
  );
  const event = {
    projectId: current.projectId,
    chatId: current.chatId,
    sessionId: "session-1" as never,
    projectionRevision: "2" as never,
  };
  current = status("waitingApproval");
  act(() => {
    for (let index = 0; index < 100; index += 1) notify(event);
  });
  await waitFor(() =>
    expect(hook.result.current.attention.get("chat-1")).toBe("approval"),
  );
  expect(load).toHaveBeenCalledTimes(2);
  current = status("completed");
  act(() => notify(event));
  await waitFor(() =>
    expect(useWorkbenchStore.getState().tabs[0].status).toBe("complete"),
  );
  expect(hook.result.current.attention.has("chat-1")).toBe(false);
  expect(useWorkbenchStore.getState().activeTabId).toBe("chat-2");
  hook.unmount();
  expect(dispose).toHaveBeenCalledOnce();
});

it("discards in-flight status reads across project generations and unsubscribes", async () => {
  seed();
  const dispose = vi.fn();
  vi.spyOn(acpDesktop, "subscribeProjectionChanges").mockResolvedValue(dispose);
  let resolve!: (value: AcpChatStatus[]) => void;
  vi.spyOn(acpDesktop, "getChatStatuses").mockImplementation(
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
  await act(async () => resolve([status("waitingApproval")]));
  expect(useWorkbenchStore.getState().tabs[0].status).toBeUndefined();
  expect(dispose).toHaveBeenCalledOnce();
  hook.unmount();
});

it("retains changes arriving during a read and ignores foreign or absent chats", async () => {
  seed();
  useWorkbenchStore.setState({
    tabs: useWorkbenchStore.getState().tabs.slice(0, 1),
  });
  let notify!: (event: AcpProjectionChangedEvent) => void;
  vi.spyOn(acpDesktop, "subscribeProjectionChanges").mockImplementation(
    async (callback) => {
      notify = callback;
      return () => undefined;
    },
  );
  let complete!: (value: AcpChatStatus[]) => void;
  const load = vi
    .spyOn(acpDesktop, "getChatStatuses")
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          complete = resolve;
        }),
    )
    .mockResolvedValue([status("completed")]);
  renderHook(() => useAgentRailStatus(true));
  await waitFor(() => expect(complete).toBeDefined());
  const event = {
    projectId: "project-1",
    chatId: "chat-1",
    sessionId: "session-1",
    projectionRevision: "2",
  } as AcpProjectionChangedEvent;
  act(() => {
    notify({ ...event, projectId: "foreign" as never });
    notify({ ...event, chatId: "absent" as never });
    notify(event);
  });
  await act(async () => complete([status("running")]));
  await waitFor(() =>
    expect(useWorkbenchStore.getState().tabs[0].status).toBe("complete"),
  );
  expect(load).toHaveBeenCalledTimes(2);
});

it("disposes a late event subscription without bootstrapping after unmount", async () => {
  seed();
  let complete!: (dispose: () => void) => void;
  vi.spyOn(acpDesktop, "subscribeProjectionChanges").mockImplementation(
    () =>
      new Promise((resolve) => {
        complete = resolve;
      }),
  );
  const load = vi.spyOn(acpDesktop, "getChatStatuses");
  const hook = renderHook(() => useAgentRailStatus(true));
  hook.unmount();
  const dispose = vi.fn();
  await act(async () => complete(dispose));
  expect(dispose).toHaveBeenCalledOnce();
  expect(load).not.toHaveBeenCalled();
});

it("reads only bounded batched status during streaming and sleeps with the hidden rail", async () => {
  seed();
  let notify!: (event: AcpProjectionChangedEvent) => void;
  const dispose = vi.fn();
  const subscribe = vi
    .spyOn(acpDesktop, "subscribeProjectionChanges")
    .mockImplementation(async (callback) => {
      notify = callback;
      return dispose;
    });
  const pages = vi.spyOn(acpDesktop, "getChatPage");
  const load = vi
    .spyOn(acpDesktop, "getChatStatuses")
    .mockImplementation(async (request) =>
      request.chatIds.map((chatId) => ({
        ...status("running"),
        chatId,
      })),
    );
  const hook = renderHook(({ visible }) => useAgentRailStatus(visible), {
    initialProps: { visible: false },
  });
  expect(subscribe).toHaveBeenCalledOnce();
  expect(load).not.toHaveBeenCalled();
  hook.rerender({ visible: true });
  await waitFor(() => expect(load).toHaveBeenCalledTimes(1));
  const event = {
    projectId: "project-1",
    chatId: "chat-1",
  } as AcpProjectionChangedEvent;
  act(() => {
    for (let index = 0; index < 200; index++) notify(event);
  });
  await waitFor(() => expect(load).toHaveBeenCalledTimes(2));
  expect(pages).not.toHaveBeenCalled();
  act(() => notify(event));
  hook.rerender({ visible: false });
  expect(dispose).not.toHaveBeenCalled();
  await new Promise((resolve) => setTimeout(resolve, 100));
  expect(load).toHaveBeenCalledTimes(2);
});

it("resumes the rail without bootstrapping unchanged chats on every visibility flip", async () => {
  seed();
  vi.spyOn(acpDesktop, "subscribeProjectionChanges").mockResolvedValue(
    () => undefined,
  );
  const load = vi
    .spyOn(acpDesktop, "getChatStatuses")
    .mockImplementation(async (request) =>
      request.chatIds.map((chatId) => ({
        ...status("completed"),
        chatId,
      })),
    );
  const hook = renderHook(({ visible }) => useAgentRailStatus(visible), {
    initialProps: { visible: true },
  });
  await waitFor(() => expect(load).toHaveBeenCalledTimes(1));
  hook.rerender({ visible: false });
  hook.rerender({ visible: true });
  await new Promise((resolve) => setTimeout(resolve, 200));
  expect(load).toHaveBeenCalledTimes(1);
});

it("does not drop overflow events or keep polling after a rescan's tabs disappear", async () => {
  vi.useFakeTimers();
  seed();
  const tabs = Array.from({ length: 130 }, (_, index) => ({
    ...useWorkbenchStore.getState().tabs[0],
    id: `chat-${index}`,
  }));
  useWorkbenchStore.setState({ tabs });
  vi.spyOn(acpDesktop, "subscribeProjectionChanges").mockResolvedValue(
    () => undefined,
  );
  const load = vi
    .spyOn(acpDesktop, "getChatStatuses")
    .mockImplementation(async (request) =>
      request.chatIds.map((chatId) => ({
        ...status("completed"),
        chatId,
      })),
    );
  const hook = renderHook(() => useAgentRailStatus(true));
  await act(async () => {});
  await act(async () => vi.advanceTimersByTimeAsync(20000));
  expect(
    load.mock.calls.some(([request]) =>
      request.chatIds.includes("chat-129" as never),
    ),
  ).toBe(true);
  // 130 chats batched in chunks of <= 64 (3 calls, not 130).
  expect(load.mock.calls.length).toBeLessThanOrEqual(4);
  expect(vi.getTimerCount()).toBe(0);
  hook.unmount();
  load.mockClear();
  const second = renderHook(() => useAgentRailStatus(true));
  await act(async () => {});
  await act(async () => vi.advanceTimersByTimeAsync(100));
  act(() => useWorkbenchStore.setState({ tabs: tabs.slice(0, 5) }));
  await act(async () => vi.advanceTimersByTimeAsync(20000));
  expect(vi.getTimerCount()).toBe(0);
  second.unmount();
});

it("skips rail refreshes for streaming deltas while working, then refreshes on turn completion", async () => {
  vi.useFakeTimers();
  seed();
  let emitChange!: (event: AcpProjectionChangedEvent) => void;
  vi.spyOn(acpDesktop, "subscribeProjectionChanges").mockImplementation(
    async (cb) => {
      emitChange = cb;
      return () => undefined;
    },
  );
  let currentTurnState: "running" | "completed" = "running";
  const load = vi
    .spyOn(acpDesktop, "getChatStatuses")
    .mockImplementation(async (request) =>
      request.chatIds.map((chatId) => ({
        ...status(currentTurnState),
        chatId,
      })),
    );
  const hook = renderHook(() => useAgentRailStatus(true));
  await act(async () => {});
  await act(async () => vi.advanceTimersByTimeAsync(300));
  expect(load).toHaveBeenCalledTimes(1);
  expect(useWorkbenchStore.getState().tabs[0].status).toBe("working");

  // Record a delta at rev 5 via the real native delta event edge.
  const deltaSub = await acpDesktop.subscribeProjectionDeltas(() => undefined);
  const deltaItem = {
    id: "item-1",
    projectId: "project-1",
    chatId: "chat-1",
    sessionId: "session-1",
    turnId: "turn-1",
    runtimeEpoch: "2",
    ordinal: 0,
    origin: "primary",
    activityId: null,
    kind: "text",
    lifecycle: "streaming",
    toolState: null,
    revision: "1",
    createdAt: 1,
    updatedAt: 2,
    terminalAt: null,
    payload: { role: "assistant", text: "streaming..." },
  };
  nativeListeners.get("acp-projection-delta-v1")?.({
    payload: {
      projectId: "project-1",
      chatId: "chat-1",
      sessionId: "session-1",
      projectionRevision: "5",
      turnId: "turn-1",
      items: [deltaItem],
    },
  });
  // Matching rev 5 change while already working -> skipped (no status refetch).
  const rev5 = {
    projectId: "project-1",
    chatId: "chat-1",
    sessionId: "session-1",
    projectionRevision: "5",
  } as AcpProjectionChangedEvent;
  act(() => emitChange(rev5));
  await act(async () => vi.advanceTimersByTimeAsync(300));
  expect(load).toHaveBeenCalledTimes(1);

  // Turn completes at rev 6 with no delta -> rail MUST refresh and leave "working".
  currentTurnState = "completed";
  act(() =>
    emitChange({
      ...rev5,
      projectionRevision:
        "6" as AcpProjectionChangedEvent["projectionRevision"],
    }),
  );
  await act(async () => vi.advanceTimersByTimeAsync(300));
  expect(load).toHaveBeenCalledTimes(2);
  expect(useWorkbenchStore.getState().tabs[0].status).toBe("complete");
  deltaSub();
  hook.unmount();
});
