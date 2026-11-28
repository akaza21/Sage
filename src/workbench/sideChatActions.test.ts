/**
 * Side chats on the real store, transitions and projection registry. Only
 * Rust's side-chat commands are faked, at the IPC edge.
 */
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { resetBrowserDesktopForTests } from "../../tests/ui/simulator/browserDesktop";
import { browserSnapshot } from "../../tests/ui/simulator/browserWorkspaceFixture";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
  pinAcpProjectionIds,
} from "../app/acpProjectionRegistry";
import { useWorkbenchStore } from "../app/store";
import type {
  AcpChatPage,
  ProjectGeneration,
  SageChatId,
  SageProjectId,
} from "../domain/acp";
import { agentSessionFixture } from "../domain/acpProjection.fixture";
import type { BootstrapSnapshot, WorkbenchTab } from "../domain/workbench";
import { useInheritedStore } from "../features/chat/inheritedComposerModelState";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { fakeNativeEachTest } from "../test/fakeNative";
import {
  cancelCloseSideChat,
  closeSideChat,
  openSideChat,
  requestCloseSideChat,
} from "./sideChatActions";
import { useSideChatState } from "./sideChatState";

const native = fakeNativeEachTest();
const initialState = useWorkbenchStore.getState();
const projectId = browserSnapshot.project!.id;
const parentId = "tab-chat";
const quote = {
  turnId: "turn",
  itemId: "answer",
  text: "quoted",
  startOffset: 0,
  endOffset: 6,
};
const sideTab: WorkbenchTab = {
  id: "side-test",
  kind: "chat",
  title: "Side chat",
  position: 1,
  pinned: false,
  dirty: false,
};

type SessionConfig = Record<string, unknown>;

/** The parent's durable page, on the Codex binding. */
function seedParent(
  modelId: string | null = "model-selected",
  sessionConfig: SessionConfig = {
    sageAgentSessionId: "parent-session",
    configOptions: [],
  },
) {
  pinAcpProjectionIds([parentId]);
  const scope = {
    projectId: projectId as SageProjectId,
    projectGeneration: String(
      useWorkbenchStore.getState().projectGeneration,
    ) as ProjectGeneration,
    chatId: parentId as SageChatId,
  };
  const store = acpProjectionStoreFor(parentId);
  store.getState().activateScope(scope);
  store.getState().applyAuthoritativePage(scope, {
    projectId,
    chatId: parentId,
    title: "Parent",
    projectionRevision: "1",
    currentSessionId: "parent-session",
    sessions: [
      agentSessionFixture({
        id: "parent-session" as never,
        bindingId: "codex-app-server" as never,
        modelId: modelId as never,
      }),
    ],
    sessionConfig,
    turns: [],
    nextCursor: null,
  } as unknown as AcpChatPage);
}

/** The project as Rust reports it after a side-chat transition. */
function snapshot(open: boolean, epoch: number): BootstrapSnapshot {
  const parent = useWorkbenchStore
    .getState()
    .tabs.find((tab) => tab.id === parentId)!;
  return {
    ...structuredClone(browserSnapshot),
    transitionEpoch: epoch,
    tabs: open ? [parent, sideTab] : [parent],
    activeTabId: open ? sideTab.id : parentId,
  };
}

/** Rust commits each open/close and asks before closing. */
function nativeCommits(confirmClose = true) {
  const commit = (open: boolean) => {
    const next = snapshot(
      open,
      useWorkbenchStore.getState().nativeTransitionEpoch + 1,
    );
    return {
      committed: true,
      transitionEpoch: next.transitionEpoch,
      snapshot: next,
      recoveryError: null,
    };
  };
  native.handle("open_side_chat", () => commit(true));
  native.handle("close_side_chat", () => commit(false));
  native.handle("get_confirm_close_side_chat", () => confirmClose);
}

const sideUi = () => useWorkbenchStore.getState().chatUiById[sideTab.id];
const sideQuotes = () =>
  (sideUi()?.attachedContext ?? []).map((context) =>
    context.kind === "transcriptQuote" ? context.text : context.kind,
  );

beforeEach(async () => {
  resetBrowserDesktopForTests();
  await useWorkbenchStore.getState().initialize();
  useSideChatState.setState({ sides: [], pendingClose: null, pairedId: null });
  cancelCloseSideChat();
  useInheritedStore.setState({}, true);
  nativeCommits();
});

afterEach(() => {
  clearAcpProjectionRegistry();
  useInheritedStore.setState({}, true);
  useWorkbenchStore.setState(initialState, true);
  resetBrowserDesktopForTests();
});

it("creates a temporary Chat on the parent's harness and model, seeded with the selection, without fork or an eager session", async () => {
  seedParent();
  await openSideChat(parentId, quote);
  expect(native.argsOf("open_side_chat")).toEqual([
    expect.objectContaining({ parentChatId: parentId }),
  ]);
  expect(native.calls.map((call) => call.command)).toEqual(["open_side_chat"]);
  expect(sideUi()).toMatchObject({
    harnessId: "codex",
    modelId: "model-selected",
  });
  expect(sideUi()?.attachedContext).toEqual([
    expect.objectContaining({
      kind: "transcriptQuote",
      sourceItemId: "answer",
      text: "quoted",
    }),
  ]);
  expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
  expect(useWorkbenchStore.getState().activeTabId).toBe(sideTab.id);
  expect(useSideChatState.getState().sides[0].parentChatId).toBe(parentId);
  expect(useSideChatState.getState().pairedId).toBe(sideTab.id);
});

it("labels the side composer only with the model it actually starts on (Codex s2/f0244)", async () => {
  // The parent shows a confirmed label with no model id, so the side chat
  // cannot know it starts on that model: it starts on the session model and
  // borrows no label.
  seedParent("model-selected", {
    sageAgentSessionId: "parent-session",
    configOptions: [],
    confirmedModel: { name: "Display only" },
  });
  await openSideChat(parentId, quote);
  expect(sideUi()?.modelId).toBe("model-selected");
  expect(useInheritedStore.getState()[sideTab.id]).toBeUndefined();
});

it("tells the label a side chat starts on no model when the parent's session has none", async () => {
  seedParent(null);
  await openSideChat(parentId, quote);
  expect(sideUi()?.modelId).toBeNull();
  expect(useInheritedStore.getState()[sideTab.id]).toBeUndefined();
});

it("starts the side chat on the wire-confirmed model rather than a stale request (R3-02)", async () => {
  seedParent("model-selected", {
    sageAgentSessionId: "parent-session",
    configOptions: [],
    confirmedModel: { id: "wire-model", name: "Synthetic replay" },
  });
  await openSideChat(parentId, quote);
  expect(sideUi()).toMatchObject({ harnessId: "codex", modelId: "wire-model" });
  expect(useInheritedStore.getState()[sideTab.id]).toMatchObject({
    id: "wire-model",
    model: "Synthetic replay",
  });
});

it("asks before closing and passes the opt-out to Rust only on confirmation", async () => {
  seedParent();
  await openSideChat(parentId, quote);
  await requestCloseSideChat(sideTab.id);
  expect(useSideChatState.getState().pendingClose).toBe(sideTab.id);
  expect(native.argsOf("close_side_chat")).toEqual([]);
  cancelCloseSideChat();
  expect(useSideChatState.getState().sides).toHaveLength(1);
  await closeSideChat(sideTab.id, true);
  expect(native.argsOf("close_side_chat")).toEqual([
    expect.objectContaining({ chatId: sideTab.id, dontAskAgain: true }),
  ]);
  expect(useSideChatState.getState().sides).toHaveLength(0);
  expect(useWorkbenchStore.getState().activeTabId).toBe(parentId);
});

it("uses the persisted native opt-out on subsequent closes", async () => {
  seedParent();
  await openSideChat(parentId, quote);
  nativeCommits(false);
  await requestCloseSideChat(sideTab.id);
  expect(useSideChatState.getState().pendingClose).toBeNull();
  expect(useSideChatState.getState().sides).toHaveLength(0);
});

it("reconciles an ambiguous native creation without replaying it", async () => {
  seedParent();
  native.handle("open_side_chat", () => {
    throw new Error("response lost");
  });
  // Rust committed the open before the reply was lost; its snapshot says so.
  vi.spyOn(
    getWorkbenchPorts().project,
    "getBootstrapSnapshot",
  ).mockResolvedValueOnce(snapshot(true, 1));
  await openSideChat(parentId, quote);
  expect(native.argsOf("open_side_chat")).toHaveLength(1);
  expect(useSideChatState.getState().sides[0].id).toBe(sideTab.id);
});

it("rethrows an IPC failure that did not commit and releases the Project lock", async () => {
  seedParent();
  native.handle("open_side_chat", () => {
    throw new Error("response lost");
  });
  await expect(openSideChat(parentId, quote)).rejects.toThrow("response lost");
  expect(useSideChatState.getState().sides).toHaveLength(0);
  expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
});

it("replaces the Project's existing side chat only after its close is confirmed", async () => {
  seedParent();
  await openSideChat(parentId, quote);
  await openSideChat(parentId, { ...quote, text: "second" });
  expect(useSideChatState.getState().pendingClose).toBe(sideTab.id);
  expect(sideQuotes()).toEqual(["quoted"]);
  await closeSideChat(sideTab.id, false);
  expect(native.argsOf("open_side_chat")).toHaveLength(2);
  expect(sideQuotes()).toEqual(["second"]);
  expect(useSideChatState.getState().sides).toHaveLength(1);
});

it("reports a selection that could not be attached and releases the Project lock", async () => {
  seedParent();
  // An empty quote is not a valid attachment.
  await expect(
    openSideChat(parentId, { ...quote, text: "", endOffset: 0 }),
  ).rejects.toThrow("could not be attached");
  expect(sideQuotes()).toEqual([]);
  expect(useWorkbenchStore.getState().projectTransitioning).toBe(false);
});

it("forgets a pending replacement when the close fails, so a later close never reopens it", async () => {
  seedParent();
  await openSideChat(parentId, quote);
  await openSideChat(parentId, { ...quote, text: "second" });
  native.handle("close_side_chat", () => {
    throw new Error("close refused");
  });
  await expect(closeSideChat(sideTab.id, false)).rejects.toThrow(
    "close refused",
  );
  nativeCommits();
  await closeSideChat(sideTab.id, false);
  expect(native.argsOf("open_side_chat")).toHaveLength(1);
  expect(useSideChatState.getState().sides).toHaveLength(0);
});

it("forgets a pending replacement when asking to close fails", async () => {
  seedParent();
  await openSideChat(parentId, quote);
  native.handle("get_confirm_close_side_chat", () => {
    throw new Error("preference unavailable");
  });
  await expect(
    openSideChat(parentId, { ...quote, text: "second" }),
  ).rejects.toThrow("preference unavailable");
  nativeCommits();
  await closeSideChat(sideTab.id, false);
  expect(native.argsOf("open_side_chat")).toHaveLength(1);
  expect(useSideChatState.getState().sides).toHaveLength(0);
});
