import { act, render, renderHook, waitFor } from "@testing-library/react";
import { Profiler } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import {
  AgentSessionChromeContext,
  clearAgentChatOwner,
  pinAgentChatOwner,
} from "../../shared/state/agentChatOwner";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
} from "./acp/state/acpProjectionRegistry";
import { useWorkbenchStore } from "../../app/store";
import type {
  AcpChatPage,
  AcpItem,
  AcpProjectionDeltaEvent,
  EntityRevision,
  ProjectGeneration,
  ProjectionRevision,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageItemId,
  SageProjectId,
  SageTurnId,
  TurnProjection,
} from "../../domain/acp";
import {
  agentSessionFixture,
  capabilitySetFixture,
} from "../../domain/acp/acpProjection.fixture";
import { AgentToolPanel } from "../browser/AgentToolPanel";
import { ChatSurface } from "./ChatSurface";
import { AcpProjectionOwnerContext } from "./acp/acpChatPresentationTypes";
import { applyDeltaToPage } from "./acp/projection/acpProjectionDelta";
import { useAcpChatActions } from "./acp/projection/useAcpChatActions";
import { useChatHarnessSelection } from "./harness-controls/useChatHarnessSelection";
import "./acp/AcpChatPresentation";

const projectId = "project-pf16" as SageProjectId;
const chatId = "chat-pf16" as SageChatId;
const sessionId = "session-pf16" as SageAgentSessionId;
const turnId = "turn-pf16" as SageTurnId;
const scope = {
  projectId,
  projectGeneration: "1" as ProjectGeneration,
  chatId,
};

function streamedTextItem(
  revision: string,
  text: string,
  lifecycle: "streaming" | "completed" = "streaming",
): AcpItem {
  return {
    id: "item-prose" as SageItemId,
    projectId,
    chatId,
    sessionId,
    turnId,
    runtimeEpoch: "1" as RuntimeEpoch,
    ordinal: 2,
    origin: "primary",
    activityId: null,
    lifecycle,
    revision: revision as EntityRevision,
    createdAt: 100,
    updatedAt: 100,
    terminalAt: lifecycle === "completed" ? 200 : null,
    kind: "text",
    toolState: null,
    payload: { role: "assistant", text },
  };
}

function userPromptItem(): AcpItem {
  return {
    id: "item-user" as SageItemId,
    projectId,
    chatId,
    sessionId,
    turnId,
    runtimeEpoch: "1" as RuntimeEpoch,
    ordinal: 1,
    origin: "primary",
    activityId: null,
    lifecycle: "completed",
    revision: "1" as EntityRevision,
    createdAt: 90,
    updatedAt: 90,
    terminalAt: 90,
    kind: "text",
    toolState: null,
    payload: { role: "user", text: "Explain PF-16" },
  };
}

function makeTurn(
  state: TurnProjection["state"] = "running",
  items: AcpItem[] = [userPromptItem(), streamedTextItem("1", "To")],
): TurnProjection {
  return {
    id: turnId,
    sessionId,
    runtimeEpoch: "1" as RuntimeEpoch,
    ordinal: 1,
    state,
    revision: "1" as EntityRevision,
    createdAt: 90,
    updatedAt: 100,
    terminalAt: state === "completed" ? 200 : null,
    items,
    activities: [],
    browserOperations: [],
    browserOperationsCollapsed: 0,
  };
}

function makePage(turn: TurnProjection = makeTurn()): AcpChatPage {
  return {
    projectId,
    chatId,
    title: "PF-16 streaming chat",
    projectionRevision: "1" as ProjectionRevision,
    currentSessionId: sessionId,
    sessions: [
      agentSessionFixture({
        id: sessionId,
        state: "active",
        residency: "hot",
        runtimeEpoch: "1" as RuntimeEpoch,
        capabilities: capabilitySetFixture({ cancel: true }),
        projectionRevision: "1" as ProjectionRevision,
      }),
    ],
    turns: [turn],
    nextCursor: null,
  };
}

function tokenDelta(revision: string, text: string): AcpProjectionDeltaEvent {
  return {
    projectId,
    chatId,
    sessionId,
    projectionRevision: revision as ProjectionRevision,
    turnId,
    items: [streamedTextItem(revision, text, "streaming")],
  };
}

const initialWorkbench = useWorkbenchStore.getState();

function seedStreamingChat() {
  useWorkbenchStore.setState({
    ...initialWorkbench,
    project: {
      id: projectId,
      name: "PF16",
      rootPath: "/repo",
      roots: [{ id: "root-1", name: "repo", path: "/repo", ordinal: 0 }],
    } as never,
    projectGeneration: 1,
    nativeTransitionEpoch: 1,
    projectTransitioning: false,
    activeTabId: chatId,
    tabs: [
      {
        id: chatId,
        kind: "chat",
        title: "PF-16 streaming chat",
      },
    ] as never,
    harnesses: [
      {
        id: "codex",
        name: "Codex",
        description: "",
        transport: "acp",
        bindingId: "codex-acp",
        installState: "available",
        source: "curated",
      },
    ] as never,
    selectedHarnessId: "codex",
    selectedModelId: "gpt-5",
    harnessDiscoveryPhase: "ready",
    chatUiById: {
      [chatId]: {
        harnessId: "codex",
        modelId: "gpt-5",
        composerText: "",
        attachedContext: [],
        queuedPrompts: [],
        sending: false,
        error: null,
      },
    } as never,
  });
  const store = acpProjectionStoreFor(chatId);
  store.getState().activateScope(scope);
  store.getState().applyAuthoritativePage(scope, makePage());
  pinAgentChatOwner(chatId);
  return store;
}

const STREAM_TOKENS = [
  ["2", "Tok"],
  ["3", "Token"],
  ["4", "Token 1"],
  ["5", "Token 1 2"],
  ["6", "Token 1 2 3"],
] as const;

describe("PF-16 multi-token streaming re-render isolation", () => {
  beforeEach(() => {
    clearAcpProjectionRegistry();
  });

  afterEach(() => {
    clearAgentChatOwner();
    clearAcpProjectionRegistry();
    useWorkbenchStore.setState(initialWorkbench, true);
  });

  it("does not re-render useAcpChatActions per streamed token, then updates on turn completion", () => {
    const store = seedStreamingChat();
    let renders = 0;
    const { result } = renderHook(() => {
      renders += 1;
      return useAcpChatActions(chatId);
    });
    expect(renders).toBe(1);
    expect(result.current.cancellableTurnId).toBe(turnId);

    for (const [rev, text] of STREAM_TOKENS) {
      act(() => {
        expect(
          store
            .getState()
            .applyProjectionDelta(tokenDelta(rev, text), applyDeltaToPage),
        ).toBe("applied");
      });
    }
    expect(renders).toBe(1);
    expect(result.current.cancellableTurnId).toBe(turnId);

    // Completing the turn clears cancellableTurnId and triggers a narrow update.
    act(() => {
      store.getState().applyAuthoritativePage(scope, {
        ...makePage(
          makeTurn("completed", [
            userPromptItem(),
            streamedTextItem("7", "Token 1 2 3", "completed"),
          ]),
        ),
        projectionRevision: "7" as ProjectionRevision,
      });
    });
    expect(result.current.cancellableTurnId).toBeNull();
    expect(renders).toBe(2);
  });

  it("does not re-render useChatHarnessSelection per streamed token, then updates on structural change", () => {
    const store = seedStreamingChat();
    const owners = new Set<string>([chatId]);
    let renders = 0;
    const { result } = renderHook(
      () => {
        renders += 1;
        return useChatHarnessSelection(chatId);
      },
      {
        wrapper: ({ children }) => (
          <AcpProjectionOwnerContext.Provider value={owners}>
            {children}
          </AcpProjectionOwnerContext.Provider>
        ),
      },
    );
    const rendersAfterMount = renders;
    expect(result.current.page?.chatId).toBe(chatId);

    for (const [rev, text] of STREAM_TOKENS) {
      act(() => {
        expect(
          store
            .getState()
            .applyProjectionDelta(tokenDelta(rev, text), applyDeltaToPage),
        ).toBe("applied");
      });
    }
    expect(renders).toBe(rendersAfterMount);

    // Completing the turn is a structural change that refreshes the selection hook.
    act(() => {
      store.getState().applyAuthoritativePage(scope, {
        ...makePage(
          makeTurn("completed", [
            userPromptItem(),
            streamedTextItem("7", "Token 1 2 3", "completed"),
          ]),
        ),
        projectionRevision: "7" as ProjectionRevision,
      });
    });
    expect(renders).toBeGreaterThan(rendersAfterMount);
    expect(result.current.page?.turns[0]?.state).toBe("completed");
  });

  it("does not re-render AgentToolPanel per streamed token", () => {
    const store = seedStreamingChat();
    let commits = 0;
    const view = render(
      <Profiler
        id="agent-tool-panel"
        onRender={() => {
          commits += 1;
        }}
      >
        <AgentToolPanel
          request={{
            tool: "files",
            chatId,
            projectId,
            generation: 1,
          }}
          onDismiss={() => undefined}
        />
      </Profiler>,
    );
    const baseline = commits;
    expect(baseline).toBeGreaterThanOrEqual(1);

    for (const [rev, text] of STREAM_TOKENS) {
      act(() => {
        expect(
          store
            .getState()
            .applyProjectionDelta(tokenDelta(rev, text), applyDeltaToPage),
        ).toBe("applied");
      });
    }
    expect(commits).toBe(baseline);
    view.unmount();
  });

  it("keeps ChatSurface quiet across streamed tokens while still updating live transcript text", async () => {
    const store = seedStreamingChat();
    const owners = new Set<string>([chatId]);
    let chromePublishes = 0;

    const view = render(
      <AcpProjectionOwnerContext.Provider value={owners}>
        <AgentSessionChromeContext.Provider
          value={() => {
            chromePublishes += 1;
          }}
        >
          <ChatSurface chatId={chatId} />
        </AgentSessionChromeContext.Provider>
      </AcpProjectionOwnerContext.Provider>,
    );

    // Wait for lazy AcpChatPresentation inside LiveAcpTranscript to mount.
    await waitFor(() => {
      expect(view.container.textContent).toContain("Explain PF-16");
    });

    const publishesBeforeStream = chromePublishes;
    expect(publishesBeforeStream).toBeGreaterThanOrEqual(1);
    for (const [rev, text] of STREAM_TOKENS) {
      act(() => {
        expect(
          store
            .getState()
            .applyProjectionDelta(tokenDelta(rev, text), applyDeltaToPage),
        ).toBe("applied");
      });
    }

    // ChatSurface stayed quiet (no chrome republishes on streamed prose)...
    expect(chromePublishes).toBe(publishesBeforeStream);
    // ...while LiveAcpTranscript updated the live streamed prose in the DOM.
    await waitFor(() => {
      expect(view.container.textContent).toContain("Token 1 2 3");
    });
    // Completing the turn triggers a structural update through ChatSurface.
    act(() => {
      store.getState().applyAuthoritativePage(scope, {
        ...makePage(
          makeTurn("completed", [
            userPromptItem(),
            streamedTextItem("7", "Token 1 2 3", "completed"),
          ]),
        ),
        projectionRevision: "7" as ProjectionRevision,
      });
    });
    expect(chromePublishes).toBeGreaterThan(publishesBeforeStream);
    view.unmount();
  });
});
