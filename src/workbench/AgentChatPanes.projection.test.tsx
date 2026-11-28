import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { useStore } from "zustand";
import { afterEach, expect, it, vi } from "vitest";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
} from "../app/acpProjectionRegistry";
import { clearAgentChatOwner } from "../app/agentChatOwner";
import { useWorkbenchStore } from "../app/store";
import { agentSessionFixture } from "../domain/acpProjection.fixture";
import type { AcpChatPage } from "../domain/acp";
import { ACP_PROJECTION_CHANGED_EVENT } from "../services/acpDesktop";
import { fakeNativeEachTest } from "../test/fakeNative";
import { settleLazyModules } from "../test/settleLazyModules";
import { AgentChatRuntimeHarness } from "../test/AgentChatRuntimeHarness";
import { AgentChatPanes } from "./AgentChatPanes";
import { registerWorkbenchSurfaces } from "./registeredSurfaces";
// The chat surface the pane loads lazily, evaluated with the file so a cold
// import does not run inside a one-second query.
import "../features/chat/ChatSurface";

// The Workbench registers its surfaces at startup; panes render through them.
registerWorkbenchSurfaces();

/** A reader of the shared projection store, standing in for the artifact pane. */
function Artifacts() {
  const page = useStore(acpProjectionStoreFor("chat-1"), (state) => state.page);
  return (
    <aside aria-label="Agent artifacts">
      Artifact session: {page?.currentSessionId}
    </aside>
  );
}
const native = fakeNativeEachTest();
const initial = useWorkbenchStore.getState();
afterEach(() => {
  cleanup();
  clearAcpProjectionRegistry();
  clearAgentChatOwner();
  useWorkbenchStore.setState(initial, true);
  vi.restoreAllMocks();
});

it("updates visible artifacts from native revisions while Chat sleeps, then restores the live Chat and draft", async () => {
  useWorkbenchStore.setState({
    project: { id: "project-1", name: "Project", roots: [] },
    projectGeneration: 7,
    nativeTransitionEpoch: 3,
    projectTransitioning: false,
    activeTabId: "chat-1",
    tabs: [
      {
        id: "chat-1",
        kind: "chat",
        title: "Task",
        position: 0,
        pinned: false,
        dirty: false,
      },
    ],
  });
  const session = agentSessionFixture({
    id: "session-1" as AcpChatPage["currentSessionId"] & string,
    runtimeEpoch: "1" as NonNullable<
      AcpChatPage["sessions"][number]["runtimeEpoch"]
    >,
    residency: "hot",
  });
  let page: AcpChatPage = {
    projectId: "project-1" as AcpChatPage["projectId"],
    chatId: "chat-1" as AcpChatPage["chatId"],
    title: "Task",
    projectionRevision: "1" as AcpChatPage["projectionRevision"],
    currentSessionId: session.id,
    sessions: [session],
    turns: [],
    nextCursor: null,
  };
  // Rust answers with its current page for chat-1.
  native.handle("get_acp_chat_page", () => page);
  // jsdom has no layout scrolling (a platform edge).
  Element.prototype.scrollIntoView = vi.fn();
  Element.prototype.scrollTo = vi.fn();
  const tree = (visible: boolean) => (
    <AgentChatRuntimeHarness>
      <AgentChatPanes visible={visible} />
      <Artifacts />
    </AgentChatRuntimeHarness>
  );
  const view = render(tree(true));
  const artifacts = screen.getByRole("complementary", {
    name: "Agent artifacts",
  });
  await waitFor(() =>
    expect(artifacts).toHaveTextContent("Artifact session: session-1"),
  );
  await settleLazyModules();
  const draft = await screen.findByRole("combobox", { name: "Message agent" });
  fireEvent.change(draft, { target: { value: "Keep this draft" } });
  view.rerender(tree(false));
  expect(draft).not.toBeVisible();
  const nextSession = agentSessionFixture({
    ...session,
    id: "session-2" as typeof session.id,
    runtimeEpoch: "2" as typeof session.runtimeEpoch,
  });
  page = {
    ...page,
    projectionRevision: "2" as AcpChatPage["projectionRevision"],
    currentSessionId: nextSession.id,
    sessions: [nextSession],
  };
  act(() =>
    native.emit(ACP_PROJECTION_CHANGED_EVENT, {
      projectId: "project-1",
      chatId: "chat-1",
      sessionId: "session-2",
      projectionRevision: "2",
    }),
  );
  await waitFor(() =>
    expect(artifacts).toHaveTextContent("Artifact session: session-2"),
  );
  expect(draft).not.toBeVisible();
  view.rerender(tree(true));
  await settleLazyModules();
  expect(screen.getByRole("combobox", { name: "Message agent" })).toBe(draft);
  expect(draft).toBeVisible();
  expect(draft).toHaveValue("Keep this draft");
});
