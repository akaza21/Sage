import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useStore } from "zustand";

import type {
  AcpChatPage,
  AcpItem,
  EntityRevision,
  ProjectionRevision,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageItemId,
  SageProjectId,
  SageTurnId,
  TurnProjection,
} from "../../../../domain/acp";
import {
  agentSessionFixture,
  capabilitySetFixture,
} from "../../../../domain/acp/acpProjection.fixture";
import { useAcpStructuralPage } from "./acpPageSelectors";
import {
  MAX_CACHED_ACP_PAGES,
  acpProjectionStoreFor,
  cachedAcpPageCount,
  clearAcpProjectionRegistry,
  peekCachedAcpPage,
} from "./acpProjectionRegistry";
import { useAcpProjectionStore } from "./acpProjectionStore";
import { useWorkbenchStore } from "../../../../app/store";
import { useAcpChatProjection } from "../projection/useAcpChatProjection";
import { useAcpChatLiveSnapshot } from "../projection/useAcpChatLiveSnapshot";
import {
  clearTauriInternals,
  installTauriInternals,
} from "../../../../test/__tests__/tauri";

type EventListener = (event: { payload: unknown }) => void;

const nativeInvokeMock = await vi.hoisted(async () =>
  (await import("../../../../test/__tests__/tauri")).createNativeInvokeMock(),
);
const ipc = vi.hoisted(() => ({
  invoke: nativeInvokeMock.invokeNative as ReturnType<
    typeof vi.fn<
      (cmd: string, args?: Record<string, unknown>) => Promise<unknown>
    >
  >,
  listeners: new Map<string, Set<EventListener>>(),
}));

vi.mock("../../../../ports/nativeInvoke", () => ({
  isTauriRuntime: nativeInvokeMock.isTauriRuntime,
  invokeNative: nativeInvokeMock.invokeNative,
}));

vi.mock("../../../../ports/desktopRuntime", () => ({
  isTauriRuntime: () => true,
  listenNative: async (event: string, handler: EventListener) => {
    let set = ipc.listeners.get(event);
    if (!set) {
      set = new Set();
      ipc.listeners.set(event, set);
    }
    set.add(handler);
    return () => {
      set?.delete(handler);
    };
  },
}));

function emitNative(event: string, payload: unknown) {
  for (const handler of [...(ipc.listeners.get(event) ?? [])]) {
    handler({ payload });
  }
}

const projectId = "project-1" as SageProjectId;
const sessionId = "session-1" as SageAgentSessionId;

function makeItem(
  chatId: string,
  turnId: string,
  itemId: string,
  ordinal: number,
  revision: string,
  text: string,
  lifecycle: AcpItem["lifecycle"] = "streaming",
): AcpItem {
  return {
    id: itemId as SageItemId,
    projectId,
    chatId: chatId as SageChatId,
    sessionId,
    turnId: turnId as SageTurnId,
    runtimeEpoch: "1" as RuntimeEpoch,
    ordinal,
    origin: "primary",
    activityId: null,
    lifecycle,
    revision: revision as EntityRevision,
    createdAt: 100 + ordinal,
    updatedAt: 100 + ordinal,
    terminalAt: lifecycle === "completed" ? 200 + ordinal : null,
    kind: "text",
    toolState: null,
    payload: { role: "assistant", text },
  };
}

function makePage(
  chatId: string,
  revision: string,
  turns: TurnProjection[],
): AcpChatPage {
  return {
    projectId,
    chatId: chatId as SageChatId,
    title: `Chat ${chatId}`,
    projectionRevision: revision as ProjectionRevision,
    currentSessionId: sessionId,
    sessions: [
      agentSessionFixture({
        id: sessionId,
        state: "active",
        residency: "hot",
        runtimeEpoch: "1" as RuntimeEpoch,
        capabilities: capabilitySetFixture(),
        projectionRevision: revision as ProjectionRevision,
      }),
    ],
    turns,
    nextCursor: null,
  };
}

function makeTurn(
  chatId: string,
  turnId: string,
  ordinal: number,
  state: TurnProjection["state"],
  items: AcpItem[],
): TurnProjection {
  return {
    id: turnId as SageTurnId,
    sessionId,
    runtimeEpoch: "1" as RuntimeEpoch,
    ordinal,
    state,
    revision: "1" as EntityRevision,
    createdAt: 100,
    updatedAt: 100,
    terminalAt: state === "completed" ? 200 : null,
    items,
    activities: [],
    browserOperations: [],
    browserOperationsCollapsed: 0,
  };
}

beforeEach(() => {
  installTauriInternals();
  ipc.invoke.mockReset();
  ipc.invoke.mockResolvedValue([]);
  ipc.listeners.clear();
  clearAcpProjectionRegistry();
  useAcpProjectionStore.getState().clear();
  useWorkbenchStore.setState({
    project: { id: projectId, name: "Sage", roots: [] } as never,
    projectGeneration: 1,
    nativeTransitionEpoch: 1,
    projectTransitioning: false,
    activeTabId: "chat-1",
    tabs: [
      { id: "chat-1", kind: "chat" },
      { id: "chat-2", kind: "chat" },
    ] as never,
  });
});

afterEach(() => {
  vi.useRealTimers();
  clearAcpProjectionRegistry();
  useAcpProjectionStore.getState().clear();
  clearTauriInternals();
});

describe("ACP transcript cache (Phase 2.3) & incremental deltas (Phase 4.1)", () => {
  it("hydrates recent chats immediately across chat switch, projectGeneration bump, and Editor->Agent remount while bounding cache size", async () => {
    const pages = new Map<string, AcpChatPage>();
    for (let i = 1; i <= 12; i += 1) {
      const id = `chat-${i}`;
      pages.set(
        id,
        makePage(id, "5", [
          makeTurn(id, `turn-${i}`, 1, "completed", [
            makeItem(
              id,
              `turn-${i}`,
              `item-${i}`,
              1,
              "1",
              `Reply ${i}`,
              "completed",
            ),
          ]),
        ]),
      );
    }
    let delaySecondLoad: ((page: AcpChatPage) => void) | null = null;
    let chat1Loads = 0;
    ipc.invoke.mockImplementation(async (cmd, args) => {
      if (cmd !== "get_acp_chat_page") return null;
      const req = (args as { request: { chatId: string } }).request;
      if (req.chatId === "chat-1") {
        chat1Loads += 1;
        if (chat1Loads === 2) {
          return new Promise<AcpChatPage>((resolve) => {
            delaySecondLoad = resolve;
          });
        }
      }
      return pages.get(req.chatId)!;
    });

    // Load 12 distinct chats to verify bounded LRU cap (10).
    for (let i = 1; i <= 12; i += 1) {
      const id = `chat-${i}`;
      const hook = renderHook(() => useAcpChatProjection(true, id));
      await waitFor(() => expect(hook.result.current?.chatId).toBe(id));
      hook.unmount();
    }
    expect(cachedAcpPageCount()).toBe(MAX_CACHED_ACP_PAGES);
    expect(peekCachedAcpPage(projectId, "chat-1")).toBeNull();
    expect(peekCachedAcpPage(projectId, "chat-12")).not.toBeNull();

    // Load chat-1 fresh, then unmount (simulating Editor->Agent) and bump projectGeneration.
    chat1Loads = 0;
    const first = renderHook(() => useAcpChatProjection(true, "chat-1"));
    await waitFor(() =>
      expect(first.result.current?.projectionRevision).toBe("5"),
    );
    first.unmount();

    act(() => useWorkbenchStore.setState({ projectGeneration: 99 }));
    const remounted = renderHook(() => useAcpChatProjection(true, "chat-1"));
    // Immediate synchronous cache hit on first render (0 pop-in while revalidating).
    expect(remounted.result.current?.chatId).toBe("chat-1");
    expect(remounted.result.current?.projectionRevision).toBe("5");
    // Background revalidation settles cleanly to newer revision.
    await waitFor(() => expect(delaySecondLoad).toBeTypeOf("function"));
    const freshChat1 = makePage("chat-1", "9", [
      makeTurn("chat-1", "turn-1", 1, "completed", [
        makeItem(
          "chat-1",
          "turn-1",
          "item-1",
          1,
          "2",
          "Updated in background",
          "completed",
        ),
      ]),
    ]);
    await act(async () => delaySecondLoad?.(freshChat1));
    await waitFor(() =>
      expect(remounted.result.current?.projectionRevision).toBe("9"),
    );
    remounted.unmount();
  });

  it("applies acp-projection-delta-v1 in place, ignores the paired changed event with 0 page reloads, drops the 2.5s poll, and shares the page with useAcpChatLiveSnapshot", async () => {
    vi.useFakeTimers();
    const initial = makePage("chat-1", "4", [
      makeTurn("chat-1", "turn-0", 0, "completed", [
        makeItem(
          "chat-1",
          "turn-0",
          "item-0",
          0,
          "1",
          "Earlier turn",
          "completed",
        ),
      ]),
      makeTurn("chat-1", "turn-1", 1, "running", [
        makeItem(
          "chat-1",
          "turn-1",
          "item-1a",
          0,
          "1",
          "Settled tool prose",
          "completed",
        ),
        makeItem("chat-1", "turn-1", "item-1b", 1, "1", "Hello", "streaming"),
      ]),
    ]);
    ipc.invoke.mockImplementation(async (cmd) =>
      cmd === "get_acp_chat_page" ? initial : null,
    );

    const projection = renderHook(() => useAcpChatProjection(true, "chat-1"));
    await vi.waitFor(() =>
      expect(projection.result.current?.projectionRevision).toBe("4"),
    );
    expect(ipc.invoke).toHaveBeenCalledTimes(1);

    // Mount a live snapshot reader for the same chat (e.g. split/side chrome):
    // must reuse the shared projection store with 0 extra get_acp_chat_page calls.
    const live = renderHook(() => useAcpChatLiveSnapshot("chat-1", true));
    expect(live.result.current.latestText).toBe("Hello");
    expect(ipc.invoke).toHaveBeenCalledTimes(1);

    const beforeTurn0 = projection.result.current!.turns[0];
    const beforeItem1a = projection.result.current!.turns[1]!.items[0];

    // Push item delta (rev 5) followed immediately by paired acp-projection-changed-v1 (rev 5).
    const updatedItem = makeItem(
      "chat-1",
      "turn-1",
      "item-1b",
      1,
      "2",
      "Hello streaming world",
      "streaming",
    );
    act(() => {
      emitNative("acp-projection-delta-v1", {
        projectId,
        chatId: "chat-1",
        sessionId,
        projectionRevision: "5",
        turnId: "turn-1",
        items: [updatedItem],
      });
      emitNative("acp-projection-changed-v1", {
        projectId,
        chatId: "chat-1",
        sessionId,
        projectionRevision: "5",
      });
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });

    // Zero extra full-page IPC calls (neither paired changed notice nor 2.5s poll fired).
    expect(ipc.invoke).toHaveBeenCalledTimes(1);
    expect(projection.result.current?.projectionRevision).toBe("5");
    expect(projection.result.current?.turns[0]).toBe(beforeTurn0);
    expect(projection.result.current?.turns[1]?.items[0]).toBe(beforeItem1a);
    const updated = projection.result.current?.turns[1]?.items[1];
    expect(updated?.kind === "text" && updated.payload.text).toBe(
      "Hello streaming world",
    );
    // Shared live snapshot reflects the delta immediately too.
    expect(live.result.current.latestText).toBe("Hello streaming world");

    // Structural change (acp-projection-changed-v1 without preceding delta) falls back to get_acp_chat_page.
    const completed = makePage("chat-1", "6", [
      initial.turns[0]!,
      makeTurn("chat-1", "turn-1", 1, "completed", [
        initial.turns[1]!.items[0]!,
        makeItem("chat-1", "turn-1", "item-1b", 1, "3", "Done", "completed"),
      ]),
    ]);
    ipc.invoke.mockResolvedValueOnce(completed);
    act(() => {
      emitNative("acp-projection-changed-v1", {
        projectId,
        chatId: "chat-1",
        sessionId,
        projectionRevision: "6",
      });
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(ipc.invoke).toHaveBeenCalledTimes(2);
    expect(projection.result.current?.projectionRevision).toBe("6");
    expect(projection.result.current?.turns[1]?.state).toBe("completed");
    live.unmount();
    projection.unmount();
  });
  it("keeps a selector-free projection owner and a structural reader still while a reply streams (PF-16)", async () => {
    const initial = makePage("chat-1", "4", [
      makeTurn("chat-1", "turn-1", 1, "running", [
        makeItem("chat-1", "turn-1", "item-1", 1, "1", "Hello", "streaming"),
      ]),
    ]);
    ipc.invoke.mockImplementation(async (cmd) =>
      cmd === "get_acp_chat_page" ? initial : null,
    );
    const renders = { owner: 0, structural: 0 };
    const owner = renderHook(() => {
      renders.owner += 1;
      return useAcpChatProjection(true, "chat-1", "read", () => null);
    });
    const whole = renderHook(() =>
      useStore(acpProjectionStoreFor("chat-1"), (state) => state.page),
    );
    const structural = renderHook(() => {
      renders.structural += 1;
      return useAcpStructuralPage("chat-1");
    });
    await waitFor(() =>
      expect(whole.result.current?.projectionRevision).toBe("4"),
    );
    await waitFor(() =>
      expect(structural.result.current?.projectionRevision).toBe("4"),
    );
    expect(owner.result.current).toBeNull();
    const settled = { ...renders };
    const textOf = (page: AcpChatPage | null | undefined) => {
      const item = page?.turns[0]?.items[0];
      return item?.kind === "text" ? item.payload.text : null;
    };
    const stream = (
      revision: string,
      text: string,
      lifecycle: AcpItem["lifecycle"] = "streaming",
    ) =>
      act(() => {
        emitNative("acp-projection-delta-v1", {
          projectId,
          chatId: "chat-1",
          sessionId,
          projectionRevision: String(Number(revision) + 4),
          turnId: "turn-1",
          items: [
            makeItem(
              "chat-1",
              "turn-1",
              "item-1",
              1,
              revision,
              text,
              lifecycle,
            ),
          ],
        });
      });

    const flushFrame = () =>
      act(
        () =>
          new Promise<void>((resolve) =>
            requestAnimationFrame(() => resolve()),
          ),
      );

    // Three streamed tokens coalesced into 1 rAF commit: the whole-page reader follows them...
    stream("2", "Hello,");
    stream("3", "Hello, streaming");
    stream("4", "Hello, streaming world");
    await flushFrame();
    expect(whole.result.current?.projectionRevision).toBe("8");
    expect(textOf(whole.result.current)).toBe("Hello, streaming world");
    // ...while the owner and the structural reader never re-render.
    expect(renders).toEqual(settled);
    expect(textOf(structural.result.current)).toBe("Hello");

    // Completing the reply is structural: the reader takes the latest page
    // once, and the owner still renders nothing.
    stream("5", "Hello, streaming world!", "completed");
    await flushFrame();
    expect(renders.structural).toBe(settled.structural + 1);
    expect(structural.result.current?.projectionRevision).toBe("9");
    expect(textOf(structural.result.current)).toBe("Hello, streaming world!");
    expect(renders.owner).toBe(settled.owner);
    expect(ipc.invoke).toHaveBeenCalledTimes(1);

    // Advancing nativeTransitionEpoch on the same chat must not re-fetch getGoalChatPage.
    act(() => {
      useWorkbenchStore.setState((s) => ({
        nativeTransitionEpoch: s.nativeTransitionEpoch + 1,
      }));
    });
    await flushFrame();
    expect(ipc.invoke).toHaveBeenCalledTimes(1);

    // Other-chat deltas are dropped before queuing; hidden visibility and 64-event
    // bursts flush immediately without waiting for requestAnimationFrame.
    const rafSpy = vi.spyOn(globalThis, "requestAnimationFrame");
    rafSpy.mockClear();
    act(() => {
      emitNative("acp-projection-delta-v1", {
        projectId,
        chatId: "chat-other",
        sessionId,
        projectionRevision: "100",
        turnId: "turn-other",
        items: [makeItem("chat-other", "turn-other", "item-o", 1, "1", "nope")],
      });
    });
    expect(rafSpy).not.toHaveBeenCalled();

    const visDesc = Object.getOwnPropertyDescriptor(
      document,
      "visibilityState",
    );
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => "hidden",
    });
    try {
      stream("6", "Hidden flush");
      expect(whole.result.current?.projectionRevision).toBe("10");
      expect(textOf(whole.result.current)).toBe("Hidden flush");
      expect(rafSpy).not.toHaveBeenCalled();
    } finally {
      if (visDesc) Object.defineProperty(document, "visibilityState", visDesc);
      else Reflect.deleteProperty(document, "visibilityState");
    }

    // Visible burst of 64 events flushes synchronously at the cap without waiting for rAF.
    rafSpy.mockImplementation(() => 999);
    for (let i = 7; i <= 70; i += 1) {
      stream(String(i), `Chunk ${i}`);
    }
    expect(whole.result.current?.projectionRevision).toBe("74");
    expect(textOf(whole.result.current)).toBe("Chunk 70");
    rafSpy.mockRestore();

    structural.unmount();
    whole.unmount();
    owner.unmount();
  });
});
