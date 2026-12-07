import { act, fireEvent, render, screen } from "@testing-library/react";
import { Profiler } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { clearAcpProjectionRegistry } from "../../app/acp/acpProjectionRegistry";
import { useAcpProjectionStore } from "../../app/acp/acpProjectionStore";
import { useWorkbenchStore } from "../../app/store";
import type {
  AcpChatPage,
  EntityRevision,
  ProjectionRevision,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageItemId,
  SageProjectId,
  SageTurnId,
  TurnProjection,
} from "../../domain/acp";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
import {
  agentSessionFixture,
  capabilitySetFixture,
} from "../../domain/acp/acpProjection.fixture";
import { ChatSurface } from "./ChatSurface";
import { useBoundChatComposerMeta } from "./composer/useBoundChatComposer";
import { AcpChatPresentation } from "./acp/AcpChatPresentation";
import { ChatMarkdown } from "./acp/turns/ChatMarkdown";
import {
  MAX_CHAT_FILE_REF_CACHE_ENTRIES,
  clearChatFileRefCache,
  resolveChatFileRefCached,
} from "./acp/turns/ChatMarkdownFileRefCache";
import {
  createTurnBlocksCache,
  projectTurnBlocks,
} from "./acp/turns/turnPresentationBlocks";
import {
  clearTauriInternals,
  installTauriInternals,
} from "../../test/__tests__/tauri";

const nativeInvokeMock = await vi.hoisted(async () =>
  (await import("../../test/__tests__/tauri")).createNativeInvokeMock(),
);
const ipc = vi.hoisted(() => ({
  invoke: nativeInvokeMock.invokeNative as ReturnType<
    typeof vi.fn<
      (cmd: string, args?: Record<string, unknown>) => Promise<unknown>
    >
  >,
}));

vi.mock("../../ports/nativeInvoke", () => ({
  isTauriRuntime: nativeInvokeMock.isTauriRuntime,
  invokeNative: nativeInvokeMock.invokeNative,
}));

vi.mock("../../ports/desktopRuntime", () => ({
  isTauriRuntime: () => true,
  listenNative: async () => () => undefined,
}));

const initialWorkbench = useWorkbenchStore.getState();

function makeTurn(
  index: number,
  text: string,
  state: TurnProjection["state"] = "completed",
  revision = "1",
): TurnProjection {
  const turnId = `turn-${index}` as SageTurnId;
  return {
    id: turnId,
    sessionId: "session-1" as SageAgentSessionId,
    runtimeEpoch: "1" as RuntimeEpoch,
    ordinal: index,
    state,
    revision: revision as EntityRevision,
    createdAt: 1_000 + index * 10,
    updatedAt: 1_000 + index * 10,
    terminalAt: state === "completed" ? 1_005 + index * 10 : null,
    items: [
      {
        id: `prompt-${index}` as SageItemId,
        projectId: "project-1" as SageProjectId,
        chatId: "chat-1" as SageChatId,
        sessionId: "session-1" as SageAgentSessionId,
        turnId,
        runtimeEpoch: "1" as RuntimeEpoch,
        ordinal: 0,
        origin: "primary",
        activityId: null,
        lifecycle: "completed",
        revision: "1" as EntityRevision,
        createdAt: 1_000 + index * 10,
        updatedAt: 1_000 + index * 10,
        terminalAt: 1_000 + index * 10,
        kind: "text",
        toolState: null,
        payload: { role: "user", text: `Prompt ${index}` },
      },
      {
        id: `answer-${index}` as SageItemId,
        projectId: "project-1" as SageProjectId,
        chatId: "chat-1" as SageChatId,
        sessionId: "session-1" as SageAgentSessionId,
        turnId,
        runtimeEpoch: "1" as RuntimeEpoch,
        ordinal: 1,
        origin: "primary",
        activityId: null,
        lifecycle: state === "completed" ? "completed" : "streaming",
        revision: revision as EntityRevision,
        createdAt: 1_001 + index * 10,
        updatedAt: 1_002 + index * 10,
        terminalAt: state === "completed" ? 1_005 + index * 10 : null,
        kind: "text",
        toolState: null,
        payload: { role: "assistant", text },
      },
    ],
    activities: [],
    browserOperations: [],
    browserOperationsCollapsed: 0,
  };
}

function makeChatPage(turns: TurnProjection[], revision = "10"): AcpChatPage {
  return {
    projectId: "project-1" as SageProjectId,
    chatId: "chat-1" as SageChatId,
    title: "Perf Chat",
    projectionRevision: revision as ProjectionRevision,
    currentSessionId: "session-1" as SageAgentSessionId,
    sessions: [
      agentSessionFixture({
        id: "session-1" as SageAgentSessionId,
        bindingId: "codex" as never,
        state: "ready",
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

beforeEach(() => {
  installTauriInternals();
  ipc.invoke.mockReset();
  clearChatFileRefCache();
  clearAcpProjectionRegistry();
  useAcpProjectionStore.getState().clear();
  useWorkbenchStore.setState(initialWorkbench, true);
});

afterEach(() => {
  clearChatFileRefCache();
  clearAcpProjectionRegistry();
  useAcpProjectionStore.getState().clear();
  useWorkbenchStore.setState(initialWorkbench, true);
  clearTauriInternals();
});

describe("Chat performance regressions (A1-A6)", () => {
  it("A1 & A3: scrolling the transcript and typing 50 characters trigger 0 ChatSurface renders", async () => {
    const chatPage = makeChatPage([
      makeTurn(0, "First settled answer"),
      makeTurn(1, "Second settled answer"),
    ]);
    ipc.invoke.mockImplementation(async (cmd) =>
      cmd === "get_acp_chat_page" ? chatPage : null,
    );
    useWorkbenchStore.setState({
      project: {
        id: "project-1",
        name: "Sage",
        roots: [{ id: "root-1", name: "Sage", ordinal: 0, path: "d:/Sage" }],
      } as never,
      projectGeneration: 1,
      nativeTransitionEpoch: 1,
      projectTransitioning: false,
      activeTabId: "chat-1",
      tabs: [{ id: "chat-1", kind: "chat", title: "Perf Chat" }] as never,
      harnesses: [
        {
          id: "codex",
          name: "Codex",
          description: "",
          source: "builtIn",
          installState: "available",
          transport: "acp",
          bindingId: "codex",
        } as never,
      ],
      selectedHarnessId: "codex",
      harnessDiscoveryPhase: "ready",
    });

    let surfaceCommits = 0;
    const { container } = render(
      <Profiler
        id="ChatSurface"
        onRender={() => {
          surfaceCommits += 1;
        }}
      >
        <ChatSurface chatId="chat-1" />
      </Profiler>,
    );

    await screen.findByText("Second settled answer");
    await act(async () => {
      await vi.dynamicImportSettled();
    });

    // Reset counter once initial mount + projection load settle.
    surfaceCommits = 0;

    // A1: scroll top-to-bottom across 20 scroll events -> 0 ChatSurface commits.
    const messageList = container.querySelector<HTMLElement>(".message-list")!;
    Object.defineProperty(messageList, "clientHeight", {
      configurable: true,
      value: 400,
    });
    Object.defineProperty(messageList, "scrollHeight", {
      configurable: true,
      value: 4_000,
    });
    let currentTop = 3_600;
    Object.defineProperty(messageList, "scrollTop", {
      configurable: true,
      get: () => currentTop,
      set: (v: number) => {
        currentTop = v;
      },
    });
    for (let step = 0; step < 20; step += 1) {
      currentTop = Math.max(0, 3_600 - step * 200);
      fireEvent.scroll(messageList);
    }
    expect(surfaceCommits).toBe(0);

    // A3: typing 50 characters into the composer -> 0 ChatSurface, Turn, or AnswerActions renders.
    const fiberKey = Object.keys(container.firstElementChild!).find((k) =>
      k.startsWith("__reactFiber$"),
    )!;
    const readFiber = (el: Element | null) =>
      (el as unknown as Record<string, { alternate?: unknown }>)[fiberKey];
    const surfaceFiberBefore = readFiber(container.firstElementChild);
    const turnFiberBefore = readFiber(container.querySelector(".acp-turn"));
    const actionsFiberBefore = readFiber(
      container.querySelector(".chat-transcript-actions"),
    );
    expect(turnFiberBefore).toBeTruthy();
    expect(actionsFiberBefore).toBeTruthy();

    let metaRenders = 0;
    function MetaProbe() {
      useBoundChatComposerMeta("chat-1");
      metaRenders += 1;
      return null;
    }
    const probe = render(<MetaProbe />);
    metaRenders = 0;

    const textbox = screen.getByRole("combobox", { name: "Message agent" });
    let typed = "";
    for (let i = 0; i < 50; i += 1) {
      typed += "a";
      fireEvent.change(textbox, { target: { value: typed } });
    }
    expect(textbox).toHaveValue("a".repeat(50));
    expect(metaRenders).toBe(0);
    // Neither ChatSurface's root section nor Turn / AnswerActions were re-rendered by typing.
    expect(readFiber(container.firstElementChild)).toBe(surfaceFiberBefore);
    expect(readFiber(container.querySelector(".acp-turn"))).toBe(
      turnFiberBefore,
    );
    expect(readFiber(container.querySelector(".chat-transcript-actions"))).toBe(
      actionsFiberBefore,
    );
    probe.unmount();
  });

  it("A2 & A6: toggling onRetry does not re-render historical turns and projectTurnBlocks reuses cached unchanged turns", async () => {
    const turns = Array.from({ length: 6 }, (_, i) =>
      makeTurn(i, `Settled answer ${i}`),
    );
    const chatPage = makeChatPage(turns);
    const retryA = vi.fn();
    const retryB = vi.fn();
    const openResource = vi.fn();
    const reviewChanges = vi.fn();

    let presentationCommits = 0;
    const { rerender } = render(
      <Profiler
        id="AcpChatPresentation"
        onRender={() => {
          presentationCommits += 1;
        }}
      >
        <AcpChatPresentation
          page={chatPage}
          projectRoots={[]}
          retentionIncomplete={false}
          hasEarlier={false}
          loadingEarlier={false}
          historyError={null}
          onLoadEarlier={vi.fn()}
          onOpenResource={openResource}
          onRetry={retryA}
          onReviewChanges={reviewChanges}
        />
      </Profiler>,
    );
    await screen.findByText("Settled answer 5");
    expect(presentationCommits).toBeGreaterThanOrEqual(1);

    // A6: per-turn block cache reuses unchanged turns when only the last turn updates.
    const cache = createTurnBlocksCache();
    const dayTimestamps = turns.map(() => null);
    const incompleteTurnIds = new Set<string>();
    const renderCompact = (turn: TurnProjection) => <div key={turn.id} />;
    const ctx = {
      page: chatPage,
      dayTimestamps,
      incompleteTurnIds,
      onOpenResource: openResource,
      onRetry: retryA,
      onReviewChanges: reviewChanges,
    };
    const firstBlocks = projectTurnBlocks(turns, ctx, renderCompact, cache);
    const nextTurns = [
      ...turns.slice(0, -1),
      makeTurn(5, "Updated latest answer", "completed", "2"),
    ];
    const nextPage = makeChatPage(nextTurns, "11");
    const secondBlocks = projectTurnBlocks(
      nextTurns,
      { ...ctx, page: nextPage, onRetry: retryB },
      renderCompact,
      cache,
    );
    // Turns 0..4 reused exact cached block tuples; only turn 5 was regenerated.
    for (let i = 0; i < 5; i += 1) {
      expect(secondBlocks[i]).toBe(firstBlocks[i]);
    }
    expect(secondBlocks[5]).not.toBe(firstBlocks[5]);

    // Rerender presentation with new onRetry; latest turn renders updated answer cleanly.
    rerender(
      <Profiler id="AcpChatPresentation" onRender={() => undefined}>
        <AcpChatPresentation
          page={nextPage}
          projectRoots={[]}
          retentionIncomplete={false}
          hasEarlier={false}
          loadingEarlier={false}
          historyError={null}
          onLoadEarlier={vi.fn()}
          onOpenResource={openResource}
          onRetry={retryB}
          onReviewChanges={reviewChanges}
        />
      </Profiler>,
    );
    await screen.findByText("Updated latest answer");
  });

  it("A5: ChatMarkdown skips file-reference IPCs while streaming and serves settled links from a bounded LRU cache", async () => {
    const owner = {
      projectId: "project-1",
      chatId: "chat-1",
      sessionId: "session-1",
    } as AgentArtifactOwner;
    ipc.invoke.mockImplementation(async (cmd, args) => {
      if (cmd !== "resolve_chat_file_reference") return null;
      const req = (args as { request: { destination: string } }).request;
      return {
        resource: { rootId: "root-1", relativePath: req.destination },
        lineNumber: null,
      };
    });

    const view = render(
      <ChatMarkdown
        text="Checking [README.md](README.md) and `src/app.ts`"
        streaming
        fileReferenceOwner={owner}
      />,
    );
    view.rerender(
      <ChatMarkdown
        text="Checking [README.md](README.md) and `src/app.ts` more text"
        streaming
        fileReferenceOwner={owner}
      />,
    );
    await act(async () => {
      await Promise.resolve();
    });
    const resolveCalls = () =>
      ipc.invoke.mock.calls.filter(
        ([cmd]) => cmd === "resolve_chat_file_reference",
      );
    // Zero resolve IPCs while streaming.
    expect(resolveCalls()).toHaveLength(0);

    // Settled render resolves once.
    view.rerender(
      <ChatMarkdown
        text="Checking [README.md](README.md) and `src/app.ts` more text"
        streaming={false}
        fileReferenceOwner={owner}
      />,
    );
    await screen.findByRole("button", { name: "Open README.md" });
    const callsAfterSettle = resolveCalls().length;
    expect(callsAfterSettle).toBe(2);

    // Remounting the same settled markdown hits the LRU cache with 0 new IPCs.
    view.unmount();
    render(
      <ChatMarkdown
        text="Checking [README.md](README.md) and `src/app.ts` more text"
        streaming={false}
        fileReferenceOwner={owner}
      />,
    );
    await screen.findByRole("button", { name: "Open README.md" });
    expect(resolveCalls().length).toBe(callsAfterSettle);

    // Bounded LRU eviction check: resolving > MAX entries evicts oldest entry.
    clearChatFileRefCache();
    ipc.invoke.mockClear();
    for (let i = 0; i < MAX_CHAT_FILE_REF_CACHE_ENTRIES + 5; i += 1) {
      await resolveChatFileRefCached("project-1", "root-1", `file-${i}.ts`);
    }
    const callsBeforeRecheck = resolveCalls().length;
    // Newest entry is still cached (0 calls).
    await resolveChatFileRefCached(
      "project-1",
      "root-1",
      `file-${MAX_CHAT_FILE_REF_CACHE_ENTRIES + 4}.ts`,
    );
    expect(resolveCalls().length).toBe(callsBeforeRecheck);
    // Oldest entry was evicted (1 call).
    await resolveChatFileRefCached("project-1", "root-1", "file-0.ts");
    expect(resolveCalls().length).toBe(callsBeforeRecheck + 1);
  });
});
