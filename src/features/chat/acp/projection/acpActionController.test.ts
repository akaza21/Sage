import { deferred } from "../../../../test/__tests__/factories";
import { describe, expect, it, vi } from "vitest";

import type { AcpProjectionScope } from "../state/acpProjectionStore";
import type {
  AcpCapabilitySet,
  AcpChatPage,
  AgentSessionProjection,
  ClientIntentId,
  CuratedBindingId,
  CuratedModelId,
  EntityRevision,
  ProjectGeneration,
  ProjectionRevision,
  RuntimeEpoch,
  SageAgentSessionId,
  SageChatId,
  SageProjectId,
  SageTurnId,
  TurnProjection,
} from "../../../../domain/acp";
import { AcpDesktopError } from "../../../../services/acpDesktop";
import {
  type AcpActionCommands,
  type AcpActionContext,
  createAcpActionController,
} from "./acpActionController";
import {
  agentSessionFixture,
  capabilitySetFixture,
} from "../../../../domain/acp/acpProjection.fixture";

const scope: AcpProjectionScope = {
  projectId: "project-a" as SageProjectId,
  projectGeneration: "3" as ProjectGeneration,
  chatId: "chat-a" as SageChatId,
};
const commandProjectGeneration = "11" as ProjectGeneration;
const bindingId = "binding-a" as CuratedBindingId;
const modelId = "model-a" as CuratedModelId;

const capabilities: AcpCapabilitySet = capabilitySetFixture({
  protocolVersion: "1",
  resumeSession: true,
  loadSession: true,
});

function session(
  residency: AgentSessionProjection["residency"],
  runtimeEpoch: string | null,
  nextRuntimeEpoch: string | null,
): AgentSessionProjection {
  return agentSessionFixture({
    id: "session-a" as SageAgentSessionId,
    bindingId,
    modelId,
    state: residency === "cold" ? "ready" : "active",
    residency,
    runtimeEpoch: runtimeEpoch as RuntimeEpoch | null,
    nextRuntimeEpoch: nextRuntimeEpoch as RuntimeEpoch | null,
    capabilities,
  });
}

function turn(
  id: string,
  ordinal: number,
  state: TurnProjection["state"],
  runtimeEpoch = "1",
): TurnProjection {
  return {
    id: id as SageTurnId,
    sessionId: "session-a" as SageAgentSessionId,
    runtimeEpoch: runtimeEpoch as RuntimeEpoch,
    ordinal,
    state,
    revision: "7" as EntityRevision,
    createdAt: 1,
    updatedAt: 2,
    terminalAt: null,
    items: [],
    activities: [],
    browserOperations: [],
    browserOperationsCollapsed: 0,
  };
}

function page(
  revision: string,
  current: AgentSessionProjection | null,
  turns: TurnProjection[] = [],
): AcpChatPage {
  return {
    projectId: scope.projectId,
    chatId: scope.chatId,
    title: "Chat",
    projectionRevision: revision as ProjectionRevision,
    currentSessionId: current?.id ?? null,
    sessions: current ? [current] : [],
    turns,
    nextCursor: null,
  };
}

async function nextMicrotask(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
}

function harness(
  initialPage: AcpChatPage,
  settleAccessMode?: () => Promise<boolean>,
) {
  let context: AcpActionContext | null = {
    scope,
    ownershipEpoch: 1,
    commandProjectGeneration,
    page: initialPage,
  };
  const applied: AcpChatPage[] = [];
  const restored: Array<{ prompt: string; attachedContext: unknown[] }> = [];
  const cleared: Array<{ prompt: string; attachedContext: unknown[] }> = [];
  const states: Array<{
    scope: AcpProjectionScope | null;
    origin: "chat" | "mode";
    busy: boolean;
    error: AcpDesktopError | null;
  }> = [];
  let intent = 0;
  const commands = {
    startSession: vi.fn(),
    activateSession: vi.fn(),
    sendTurn: vi.fn(),
    cancelTurn: vi.fn(),
    steerTurn: vi.fn(),
    closeSession: vi.fn(),
    endSession: vi.fn(),
    setSessionMode: vi.fn(),
    setSessionConfigOption: vi.fn(),
    queueSessionConfigChoice: vi.fn(),
  } as unknown as AcpActionCommands;
  const controller = createAcpActionController({
    commands,
    getContext: () => context,
    ...(settleAccessMode ? { settleAccessMode } : {}),
    applyAuthoritativePage: (_scope, authoritative) => {
      applied.push(authoritative);
      if (context) context = { ...context, page: authoritative };
      return "accepted";
    },
    clearComposer: (_context, prompt, attachedContext) =>
      cleared.push({ prompt, attachedContext: [...attachedContext] }),
    restoreComposer: (_context, prompt, attachedContext) =>
      restored.push({ prompt, attachedContext: [...attachedContext] }),
    onStateChange: (state) =>
      states.push({
        scope: state.scope,
        origin: state.origin,
        busy: state.busy,
        error: state.error,
      }),
    createIntentId: () => `intent-${++intent}` as ClientIntentId,
  });
  return {
    controller,
    commands,
    applied,
    restored,
    cleared,
    states,
    setContext: (value: AcpActionContext | null) => {
      context = value;
    },
    getContext: () => context,
  };
}

describe("ACP action controller", () => {
  it("sends annotation-only context while clearing the original empty draft", async () => {
    const test = harness(page("10", session("hot", "2", null)));
    vi.mocked(test.commands.sendTurn).mockResolvedValue({
      projection: page("11", session("hot", "2", null)),
    });
    const quote = {
      kind: "transcriptQuote" as const,
      ordinal: 1,
      sourceTurnId: "t",
      sourceItemId: "i",
      text: "quote",
      startOffset: 0,
      endOffset: 5,
    };
    await expect(
      test.controller.submit("", [quote], bindingId, modelId),
    ).resolves.toBe("applied");
    expect(test.commands.sendTurn).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: "Please respond to the attached context.",
        attachedContext: [quote],
      }),
    );
    expect(test.cleared).toEqual([{ prompt: "", attachedContext: [quote] }]);
  });
  it("sends staged pasted text alone without writing a prompt into the draft", async () => {
    const test = harness(page("10", session("hot", "2", null)));
    vi.mocked(test.commands.sendTurn).mockRejectedValue(
      new AcpDesktopError({
        kind: "invalidRequest",
        message: "Prompt text and file attachments exceed the budget.",
      }),
    );
    await expect(
      test.controller.submit("", [], bindingId, modelId, { revision: "r1" }),
    ).resolves.toBe("rejected");
    expect(test.commands.sendTurn).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: "Please respond to the attached context.",
        staged: { revision: "r1" },
      }),
    );
    expect(test.cleared).toEqual([{ prompt: "", attachedContext: [] }]);
    expect(test.restored).toEqual([{ prompt: "", attachedContext: [] }]);
  });
  it("names no staged files unless the send asks for them", async () => {
    const test = harness(page("10", session("hot", "2", null)));
    vi.mocked(test.commands.sendTurn).mockResolvedValue({
      projection: page("11", session("hot", "2", null)),
    });
    await test.controller.submit("Queued", [], bindingId, modelId);
    expect(
      vi.mocked(test.commands.sendTurn).mock.calls[0][0],
    ).not.toHaveProperty("staged");
    const retryOf = "turn-1" as SageTurnId;
    await test.controller.submit("Again", [], bindingId, modelId, { retryOf });
    expect(test.commands.sendTurn).toHaveBeenLastCalledWith(
      expect.objectContaining({ prompt: "Again", staged: { retryOf } }),
    );
  });
  it("sends attachment-only context and still refuses an empty send", async () => {
    const test = harness(page("10", session("hot", "2", null)));
    vi.mocked(test.commands.sendTurn).mockResolvedValue({
      projection: page("11", session("hot", "2", null)),
    });
    await expect(
      test.controller.submit("  ", [], bindingId, modelId),
    ).resolves.toBe("rejected");
    expect(test.commands.sendTurn).not.toHaveBeenCalled();
    const image = {
      kind: "image" as const,
      artifactId: "00000000-0000-4000-8000-000000000000",
      mediaType: "image/png" as const,
      width: 1,
      height: 1,
      byteLength: 1,
      sha256: "a".repeat(64),
      label: "sample.png",
    };
    await expect(
      test.controller.submit("", [image], bindingId, modelId),
    ).resolves.toBe("applied");
    expect(test.commands.sendTurn).toHaveBeenCalledWith(
      expect.objectContaining({
        prompt: "Please respond to the attached context.",
        attachedContext: [image],
      }),
    );
  });
  it("rejects a mode that is no longer advertised before enqueueing", async () => {
    const initial = {
      ...page("10", session("hot", "2", null)),
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "2",
        configRevision: "3",
        modes: {
          currentModeId: "ask",
          availableModes: [{ id: "ask", name: "Ask" }],
        },
        configOptions: [],
      },
    };
    const test = harness(initial);

    await expect(test.controller.setSessionMode("code")).resolves.toBe(
      "rejected",
    );
    expect(test.commands.setSessionMode).not.toHaveBeenCalled();
    expect(test.states).toHaveLength(0);
  });

  it("never sends a set-mode request for the mode that is already current", async () => {
    const initial = {
      ...page("10", session("hot", "2", null)),
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "2",
        configRevision: "3",
        modes: {
          currentModeId: "ask",
          availableModes: [
            { id: "ask", name: "Ask" },
            { id: "code", name: "Code" },
          ],
        },
        configOptions: [],
      },
    };
    const test = harness(initial);

    await expect(test.controller.setSessionMode("ask")).resolves.toBe(
      "ignoredStale",
    );
    expect(test.commands.setSessionMode).not.toHaveBeenCalled();

    const pending = test.controller.setSessionMode("code");
    test.setContext({
      ...test.getContext()!,
      page: {
        ...initial,
        sessionConfig: {
          ...initial.sessionConfig,
          modes: { ...initial.sessionConfig.modes, currentModeId: "code" },
        },
      },
    });
    await expect(pending).resolves.toBe("ignoredStale");
    expect(test.commands.setSessionMode).not.toHaveBeenCalled();
  });

  it("revalidates the mode against the live config before dispatch", async () => {
    const initial = {
      ...page("10", session("hot", "2", null)),
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "2",
        configRevision: "3",
        modes: {
          currentModeId: "ask",
          availableModes: [
            { id: "ask", name: "Ask" },
            { id: "code", name: "Code" },
          ],
        },
        configOptions: [],
      },
    };
    const test = harness(initial);
    const pending = test.controller.setSessionMode("code");
    test.setContext({
      ...test.getContext()!,
      page: {
        ...initial,
        projectionRevision: "11" as ProjectionRevision,
        sessionConfig: {
          ...initial.sessionConfig,
          configRevision: "3",
          modes: {
            currentModeId: "ask",
            availableModes: [{ id: "ask", name: "Ask" }],
          },
        },
      },
    });

    await expect(pending).resolves.toBe("ignoredStale");
    expect(test.commands.setSessionMode).not.toHaveBeenCalled();
  });

  it("does not optimistically echo a mode and carries exact config authority", async () => {
    const initial = {
      ...page("10", session("hot", "2", null)),
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "2",
        configRevision: "3",
        modes: {
          currentModeId: "ask",
          availableModes: [
            { id: "ask", name: "Ask" },
            { id: "code", name: "Code" },
          ],
        },
        configOptions: [],
      },
    };
    const test = harness(initial);
    let finish!: (value: { projection: AcpChatPage }) => void;
    vi.mocked(test.commands.setSessionMode!).mockImplementation(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const pending = test.controller.setSessionMode("code");
    await Promise.resolve();
    await Promise.resolve();
    expect(test.getContext()?.page.sessionConfig?.modes?.currentModeId).toBe(
      "ask",
    );
    expect(test.applied).toHaveLength(0);
    expect(test.commands.setSessionMode).toHaveBeenCalledWith(
      expect.objectContaining({
        modeId: "code",
        expectedConfigRevision: "3",
        expectedProjectionRevision: "10",
        sessionId: "session-a",
        runtimeEpoch: "2",
        projectGeneration: commandProjectGeneration,
      }),
    );
    finish({ projection: initial });
    expect(await pending).toBe("applied");
    expect(test.getContext()?.page.sessionConfig?.modes?.currentModeId).toBe(
      "ask",
    );
  });
  it("does not leave a mode pending after it collides with a prompt action", async () => {
    const initial = {
      ...page("10", session("hot", "2", null)),
      sessionConfig: {
        sageAgentSessionId: "session-a",
        runtimeEpoch: "2",
        configRevision: "3",
        modes: {
          currentModeId: "ask",
          availableModes: [
            { id: "ask", name: "Ask" },
            { id: "code", name: "Code" },
          ],
        },
        configOptions: [],
      },
    };
    const test = harness(initial);
    const pendingPrompt = deferred<{ projection: AcpChatPage }>();
    vi.mocked(test.commands.sendTurn).mockReturnValue(pendingPrompt.promise);

    const prompt = test.controller.submit("Prompt", [], bindingId, modelId);
    await nextMicrotask();
    await expect(test.controller.setSessionMode("code")).resolves.toBe(
      "rejected",
    );
    expect(test.states.at(-1)).toMatchObject({
      origin: "mode",
      busy: false,
      error: {
        message: "Another action is already in progress for this chat.",
      },
    });

    pendingPrompt.resolve({ projection: initial });
    await expect(prompt).resolves.toBe("applied");
  });

  it("exposes no retained presentation snapshot after notifications", () => {
    const test = harness(page("1", null));

    expect(test.controller).not.toHaveProperty("getState");
  });

  it("serially starts, activates, and sends using each authoritative projection", async () => {
    const test = harness(page("1", null));
    const created = page("2", session("cold", null, "1"));
    const active = page("3", session("hot", "1", null));
    const sent = page("4", session("hot", "1", null), [
      turn("turn-a", 1, "running"),
    ]);
    vi.mocked(test.commands.startSession).mockResolvedValue({
      projection: created,
    });
    vi.mocked(test.commands.activateSession).mockResolvedValue({
      projection: active,
    });
    vi.mocked(test.commands.sendTurn).mockResolvedValue({ projection: sent });

    await expect(
      test.controller.submit("  hello  ", [], bindingId, modelId),
    ).resolves.toBe("applied");

    expect(test.commands.startSession).toHaveBeenCalledWith(
      expect.objectContaining({
        projectGeneration: commandProjectGeneration,
        expectedProjectionRevision: "1",
        clientIntentId: "intent-1",
      }),
    );
    expect(test.commands.activateSession).toHaveBeenCalledWith(
      expect.objectContaining({
        expectedProjectionRevision: "2",
        runtimeEpoch: "1",
        clientIntentId: "intent-2",
      }),
    );
    expect(test.commands.sendTurn).toHaveBeenCalledWith(
      expect.objectContaining({
        target: "session",
        expectedProjectionRevision: "3",
        runtimeEpoch: "1",
        prompt: "hello",
        clientIntentId: "intent-3",
      }),
    );
    expect(
      vi.mocked(test.commands.sendTurn).mock.calls[0]?.[0],
    ).not.toHaveProperty("attachedContext");
    expect(test.applied).toEqual([created, active, sent]);
    expect(test.cleared).toEqual([{ prompt: "hello", attachedContext: [] }]);
    expect(test.restored).toEqual([]);
  });

  it("carries typed attached context through send and composer clearing", async () => {
    const test = harness(page("5", session("hot", "1", null)));
    const sent = page("6", session("hot", "1", null));
    vi.mocked(test.commands.sendTurn).mockResolvedValue({ projection: sent });
    const attachedContext = [
      {
        kind: "diffLineComment" as const,
        diffRef: {
          projectId: scope.projectId,
          chatId: scope.chatId,
          sessionId: "session-a",
          runtimeEpoch: "1",
          turnId: "turn-source",
          itemId: "item-source",
          diffOrdinal: 0 as const,
          snapshotRevision: "1",
          rootId: "root-a",
          relativePath: "src/app.ts",
          contentDigest: "a".repeat(64),
        } as never,
        side: "new" as const,
        startLine: "4",
        endLine: "4",
        note: "Keep this explicit",
      },
    ];

    await expect(
      test.controller.submit("Fix it", attachedContext, bindingId, modelId),
    ).resolves.toBe("applied");
    expect(test.commands.sendTurn).toHaveBeenCalledWith(
      expect.objectContaining({ attachedContext }),
    );
    expect(test.cleared).toEqual([{ prompt: "Fix it", attachedContext }]);
  });

  it("retains a native Goal across a Goal-neutral turn mutation for the same Session epoch", async () => {
    const goal = {
      kind: "goal" as const,
      snapshot: {
        objective: "Ship safely",
        status: "active" as const,
        tokenBudget: null,
        tokensUsed: 2,
        timeUsedSeconds: 3,
        createdAt: null,
        updatedAt: null,
      },
    };
    const test = harness({ ...page("5", session("hot", "1", null)), goal });
    vi.mocked(test.commands.sendTurn).mockResolvedValue({
      projection: page("6", session("hot", "1", null)),
    });
    await expect(
      test.controller.submit("hello", [], bindingId, modelId),
    ).resolves.toBe("applied");
    expect(test.applied[0]?.goal).toEqual(goal);
  });

  it.each(["updated", "cleared"] as const)(
    "keeps an intervening %s Goal when a delayed turn mutation settles",
    async (change) => {
      const initial = {
        ...page("5", session("hot", "1", null)),
        goal: { kind: "loading" as const },
      };
      const test = harness(initial);
      const pending = deferred<{ projection: AcpChatPage }>();
      vi.mocked(test.commands.sendTurn).mockReturnValue(pending.promise);
      const submitted = test.controller.submit("hello", [], bindingId, modelId);
      await nextMicrotask();
      const latestGoal =
        change === "cleared"
          ? ({ kind: "noGoal" } as const)
          : ({
              kind: "goal",
              snapshot: {
                objective: "New Goal",
                status: "active",
                tokenBudget: null,
                tokensUsed: 1,
                timeUsedSeconds: 2,
                createdAt: null,
                updatedAt: null,
              },
            } as const);
      test.setContext({
        ...test.getContext()!,
        page: { ...initial, goal: latestGoal },
      });
      pending.resolve({ projection: page("6", session("hot", "1", null)) });
      await expect(submitted).resolves.toBe("applied");
      expect(test.applied[0]?.goal).toEqual(latestGoal);
    },
  );

  it("sends a reviewed browser page context only with an explicit submit", async () => {
    const test = harness(page("5", session("hot", "1", null)));
    const sent = page("6", session("hot", "1", null));
    vi.mocked(test.commands.sendTurn).mockResolvedValue({ projection: sent });
    const attachedContext = [
      {
        kind: "browserPage" as const,
        tabId: "browser-1",
        url: "https://example.com/article",
        title: "Example article",
        text: "Article text",
      },
    ];
    expect(test.commands.sendTurn).not.toHaveBeenCalled();
    await expect(
      test.controller.submit("Summarize", attachedContext, bindingId, modelId),
    ).resolves.toBe("applied");
    expect(test.commands.sendTurn).toHaveBeenCalledWith(
      expect.objectContaining({ attachedContext }),
    );
    expect(test.cleared).toEqual([{ prompt: "Summarize", attachedContext }]);
  });

  it("sends Annotate's browser elements with the prompt (AP-H1)", async () => {
    const test = harness(page("5", session("hot", "1", null)));
    vi.mocked(test.commands.sendTurn).mockResolvedValue({
      projection: page("6", session("hot", "1", null)),
    });
    const attachedContext = [1, 2].map((ordinal) => ({
      kind: "browserElement" as const,
      target: "element" as const,
      ordinal,
      tabId: "browser-1",
      url: "https://example.com/cart",
      title: "Cart",
      selector: "main > :nth-child(2 of button)",
      role: "button",
      name: "Place order",
      text: "Place order",
      box: { x: 4, y: 8, width: 160, height: 40 },
      comment: ordinal === 1 ? "Disable until ticked" : "",
    }));
    await expect(
      test.controller.submit("Fix", attachedContext, bindingId, modelId),
    ).resolves.toBe("applied");
    expect(test.commands.sendTurn).toHaveBeenCalledWith(
      expect.objectContaining({ prompt: "Fix", attachedContext }),
    );
  });

  it("activates a cold durable session at nextRuntimeEpoch before sending", async () => {
    const test = harness(page("5", session("cold", null, "4")));
    const active = page("6", session("hot", "4", null));
    const sent = page("7", session("hot", "4", null));
    vi.mocked(test.commands.activateSession).mockResolvedValue({
      projection: active,
    });
    vi.mocked(test.commands.sendTurn).mockResolvedValue({ projection: sent });

    await test.controller.submit("resume", [], bindingId, modelId);

    expect(test.commands.startSession).not.toHaveBeenCalled();
    expect(test.commands.activateSession).toHaveBeenCalledWith(
      expect.objectContaining({ runtimeEpoch: "4" }),
    );
    expect(test.commands.sendTurn).toHaveBeenCalledWith(
      expect.objectContaining({ runtimeEpoch: "4", prompt: "resume" }),
    );
  });

  it("sends to the head session that activation linked in", async () => {
    const test = harness(page("5", session("cold", null, "4")));
    const linked = {
      ...session("hot", "1", null),
      id: "session-b" as SageAgentSessionId,
    };
    const earlier = {
      ...session("cold", null, null),
      state: "closed" as const,
    };
    const active = { ...page("6", linked), sessions: [earlier, linked] };
    vi.mocked(test.commands.activateSession).mockResolvedValue({
      projection: active,
    });
    vi.mocked(test.commands.sendTurn).mockResolvedValue({ projection: active });

    await expect(
      test.controller.submit("continue", [], bindingId, modelId),
    ).resolves.toBe("applied");

    expect(test.commands.activateSession).toHaveBeenCalledWith(
      expect.objectContaining({ sessionId: "session-a", runtimeEpoch: "4" }),
    );
    expect(test.commands.sendTurn).toHaveBeenCalledWith(
      expect.objectContaining({ sessionId: "session-b", runtimeEpoch: "1" }),
    );
  });

  it("holds the prompt until the pending permission mode has settled", async () => {
    const settling = deferred<boolean>();
    const test = harness(
      page("5", session("hot", "2", null)),
      () => settling.promise,
    );
    vi.mocked(test.commands.sendTurn).mockResolvedValue({
      projection: page("6", session("hot", "2", null)),
    });

    const action = test.controller.submit("gated", [], bindingId, modelId);
    await nextMicrotask();
    expect(test.commands.sendTurn).not.toHaveBeenCalled();

    settling.resolve(true);
    await action;
    expect(test.commands.sendTurn).toHaveBeenCalledWith(
      expect.objectContaining({ prompt: "gated" }),
    );
  });

  it("never dispatches under a permission mode that failed to persist", async () => {
    const test = harness(page("5", session("hot", "2", null)), () =>
      Promise.resolve(false),
    );

    await expect(
      test.controller.submit("unsafe", [], bindingId, modelId),
    ).resolves.toBe("rejected");

    expect(test.commands.sendTurn).not.toHaveBeenCalled();
    expect(test.commands.startSession).not.toHaveBeenCalled();
    expect(test.restored).toEqual([{ prompt: "unsafe", attachedContext: [] }]);
    expect(test.states.at(-2)?.error).not.toBeNull();
  });

  it("retains the source prompt when its Chat changes during session start", async () => {
    const test = harness(page("1", null));
    const starting = deferred<{ projection: AcpChatPage }>();
    vi.mocked(test.commands.startSession).mockReturnValue(starting.promise);
    const action = test.controller.submit("Keep in A", [], bindingId, modelId);
    await nextMicrotask();
    const nextScope = { ...scope, chatId: "chat-b" as SageChatId };
    test.setContext({
      scope: nextScope,
      ownershipEpoch: 1,
      commandProjectGeneration,
      page: { ...page("1", null), chatId: nextScope.chatId },
    });

    starting.resolve({ projection: page("2", session("cold", null, "1")) });

    await expect(action).resolves.toBe("ignoredStale");
    expect(test.cleared).toEqual([
      { prompt: "Keep in A", attachedContext: [] },
    ]);
    expect(test.restored).toEqual([
      { prompt: "Keep in A", attachedContext: [] },
    ]);
    expect(test.commands.activateSession).not.toHaveBeenCalled();
    expect(test.commands.sendTurn).not.toHaveBeenCalled();
  });

  it("retains the source prompt when its Chat changes during session activation", async () => {
    const test = harness(page("2", session("cold", null, "1")));
    const activating = deferred<{ projection: AcpChatPage }>();
    vi.mocked(test.commands.activateSession).mockReturnValue(
      activating.promise,
    );
    const action = test.controller.submit(
      "Keep activation prompt",
      [],
      bindingId,
      modelId,
    );
    await nextMicrotask();
    const nextScope = { ...scope, chatId: "chat-b" as SageChatId };
    test.setContext({
      scope: nextScope,
      ownershipEpoch: 1,
      commandProjectGeneration,
      page: { ...page("1", null), chatId: nextScope.chatId },
    });

    activating.resolve({
      projection: page("3", session("hot", "1", null)),
    });

    await expect(action).resolves.toBe("ignoredStale");
    expect(test.cleared).toEqual([
      { prompt: "Keep activation prompt", attachedContext: [] },
    ]);
    expect(test.restored).toEqual([
      { prompt: "Keep activation prompt", attachedContext: [] },
    ]);
    expect(test.commands.sendTurn).not.toHaveBeenCalled();
  });

  it.each([
    ["binding", "binding-b" as CuratedBindingId, modelId],
    ["model", bindingId, "model-b" as CuratedModelId],
  ])(
    "creates a new immutable session when the selected %s changes",
    async (_label, nextBinding, nextModel) => {
      const test = harness(page("5", session("hot", "1", null)));
      const createdSession = {
        ...session("cold", null, "2"),
        bindingId: nextBinding,
        modelId: nextModel,
      };
      const activeSession = {
        ...createdSession,
        state: "active" as const,
        residency: "hot" as const,
        runtimeEpoch: "2" as RuntimeEpoch,
        nextRuntimeEpoch: null,
      };
      vi.mocked(test.commands.startSession).mockResolvedValue({
        projection: page("6", createdSession),
      });
      vi.mocked(test.commands.activateSession).mockResolvedValue({
        projection: page("7", activeSession),
      });
      vi.mocked(test.commands.sendTurn).mockResolvedValue({
        projection: page("8", activeSession),
      });

      await expect(
        test.controller.submit("new attempt", [], nextBinding, nextModel),
      ).resolves.toBe("applied");
      expect(test.commands.startSession).toHaveBeenCalledWith(
        expect.objectContaining({
          bindingId: nextBinding,
          modelId: nextModel,
        }),
      );
      expect(test.commands.activateSession).toHaveBeenCalledWith(
        expect.objectContaining({ runtimeEpoch: "2" }),
      );
      expect(test.commands.sendTurn).toHaveBeenCalledWith(
        expect.objectContaining({ runtimeEpoch: "2" }),
      );
    },
  );

  it("does not send when session start returns a different binding or model", async () => {
    const test = harness(page("1", null));
    vi.mocked(test.commands.startSession).mockResolvedValue({
      projection: page("2", {
        ...session("cold", null, "1"),
        bindingId: "binding-other" as CuratedBindingId,
      }),
    });

    await expect(
      test.controller.submit("keep this prompt", [], bindingId, modelId),
    ).resolves.toBe("rejected");
    expect(test.commands.activateSession).not.toHaveBeenCalled();
    expect(test.commands.sendTurn).not.toHaveBeenCalled();
    expect(test.restored).toEqual([
      { prompt: "keep this prompt", attachedContext: [] },
    ]);
  });

  it.each([
    ["project", { ...scope, projectId: "project-b" as SageProjectId }],
    ["chat", { ...scope, chatId: "chat-b" as SageChatId }],
    ["generation", { ...scope, projectGeneration: "4" as ProjectGeneration }],
  ])(
    "ignores a late completion after the %s changes",
    async (_label, nextScope) => {
      const test = harness(page("5", session("hot", "1", null)));
      const pending = deferred<{ projection: AcpChatPage }>();
      vi.mocked(test.commands.sendTurn).mockReturnValue(pending.promise);
      const action = test.controller.submit("late", [], bindingId, modelId);
      await nextMicrotask();
      test.setContext({
        scope: nextScope,
        ownershipEpoch: 1,
        commandProjectGeneration: "12" as ProjectGeneration,
        page: page("1", null),
      });

      pending.resolve({ projection: page("6", session("hot", "1", null)) });
      await expect(action).resolves.toBe("ignoredStale");
      expect(test.applied).toEqual([]);
      expect(test.restored).toEqual([]);
    },
  );

  it("clears a non-slash draft optimistically before startSession resolves and restores on failure", async () => {
    const test = harness(page("1", null));
    const starting = deferred<{ projection: AcpChatPage }>();
    vi.mocked(test.commands.startSession).mockReturnValue(starting.promise);

    const action = test.controller.submit(
      "Cold start prompt",
      [],
      bindingId,
      modelId,
    );
    await nextMicrotask();
    // Cleared immediately while startSession is still pending.
    expect(test.cleared).toEqual([
      { prompt: "Cold start prompt", attachedContext: [] },
    ]);
    expect(test.restored).toEqual([]);

    starting.reject(new Error("harness unavailable"));
    await expect(action).resolves.toBe("rejected");
    expect(test.restored).toEqual([
      { prompt: "Cold start prompt", attachedContext: [] },
    ]);
  });
});
