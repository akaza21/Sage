import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import type {
  AcpChatPage,
  ProjectionRevision,
  RuntimeEpoch,
  SageAgentSessionId,
} from "../../domain/acp";
import { useSubagentPaneStore } from "../../shared/state/subagentPaneStore";
import { projectRecentAgents } from "../artifacts/agentArtifactTabPresentation";
import { AgentTaskSubagentSummary } from "./AgentTaskSubagentSummary";
import { SubagentSurface } from "./SubagentSurface";
import { subagentTimes } from "./SubagentResourceRows";
import { resetSubagentLiveness } from "./subagentLiveness";

const nativeInvokeMock = await vi.hoisted(async () =>
  (await import("../../test/__tests__/tauri")).createNativeInvokeMock(
    undefined,
    { runtime: false },
  ),
);
const readChild = nativeInvokeMock.invokeNative;
const desktop = {
  get runtime() {
    return nativeInvokeMock.isTauriRuntime();
  },
  set runtime(value: boolean) {
    nativeInvokeMock.setRuntime(value);
  },
};
vi.mock("../../ports/nativeInvoke", async (importOriginal) => ({
  ...((await importOriginal()) as object),
  invokeNative: nativeInvokeMock.invokeNative,
  isTauriRuntime: nativeInvokeMock.isTauriRuntime,
}));
const childNotices = vi.hoisted(
  () => new Map<string, (epoch: number) => void>(),
);
const subscribeGate = vi.hoisted(() => ({
  wait: null as Promise<void> | null,
}));
vi.mock("../../services/acpChildTranscript", async (importOriginal) => ({
  ...((await importOriginal()) as object),
  subscribeChildProjectionChanges: async (
    projectId: string,
    chatId: string,
    onEpoch: (epoch: number) => void,
  ) => {
    if (subscribeGate.wait) await subscribeGate.wait;
    childNotices.set(projectId + "/" + chatId, onEpoch);
    return () => childNotices.delete(projectId + "/" + chatId);
  },
}));
// In the app the chat's Markdown renderer has loaded long before a subagent
// view can open. Load it once here, so no test spends its findBy budget on a
// cold module transform.
beforeAll(async () => {
  await import("../../features/chat/acp/turns/ChatMarkdown");
});
afterEach(() => {
  readChild.mockReset();
  childNotices.clear();
  subscribeGate.wait = null;
  desktop.runtime = false;
  useSubagentPaneStore.getState().clear();
  resetSubagentLiveness();
});

function childPage(): AcpChatPage {
  return {
    projectId: "project",
    chatId: "chat",
    projectionRevision: "7",
    currentSessionId: "session",
    sessions: [
      {
        id: "session",
        runtimeEpoch: "2",
        capabilities: { childTranscriptRead: true },
      },
    ],
    turns: [
      {
        id: "turn",
        sessionId: "session",
        runtimeEpoch: "2",
        items: [
          {
            id: "spawn",
            kind: "collaboration",
            payload: {
              agentKey: "child",
              receiverLabels: [],
              agentStates: [],
            },
          },
        ],
        activities: [],
      },
    ],
  } as unknown as AcpChatPage;
}

const current = {
  kind: "current",
  snapshot: {
    childThreadId: "child",
    parentThreadId: "parent",
    retentionLimited: false,
    turns: [],
  },
};

it.each([
  [
    "stale revision",
    { kind: "conflict", resource: "projectionRevision" },
    "Child transcript read is stale. Reopen this view after the chat updates.",
  ],
  [
    "stale owner",
    { kind: "conflict", resource: "session" },
    "Child transcript read is stale. Reopen this view after the chat updates.",
  ],
  [
    "rejected",
    { kind: "rejected" },
    "Child transcript read was rejected. No transcript was loaded.",
  ],
  [
    "unavailable",
    { kind: "unavailable" },
    "Child transcript is unavailable. Try reopening this view.",
  ],
  [
    "recovery required",
    { kind: "recoveryRequired" },
    "Child transcript read needs recovery. Reload the session.",
  ],
  [
    "unknown",
    "private wire details",
    "Child transcript is unavailable. Try reopening this view.",
  ],
])("shows a bounded truthful %s failure", async (_name, failure, message) => {
  readChild.mockRejectedValue(
    typeof failure === "object"
      ? { ...failure, message: "private wire details" }
      : failure,
  );
  render(
    <SubagentSurface
      page={childPage()}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  expect(await screen.findByText(message)).toBeVisible();
  expect(screen.queryByText("private wire details")).toBeNull();
  expect(screen.queryByText("No child activity was captured.")).toBeNull();
  expect(readChild).toHaveBeenCalledTimes(1);
});

it("shows too-large without claiming an empty or partial transcript", async () => {
  readChild.mockResolvedValue({ kind: "tooLarge" });
  render(
    <SubagentSurface
      page={childPage()}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  expect(
    await screen.findByText("Child transcript is too large to display."),
  ).toBeVisible();
  expect(screen.queryByText("No child activity was captured.")).toBeNull();
});

it.each(["capability", "epoch", "child", "session"])(
  "never dispatches with missing or mismatched %s",
  (guard) => {
    const page = childPage();
    if (guard === "capability")
      page.sessions![0].capabilities!.childTranscriptRead = false;
    if (guard === "epoch") page.sessions![0].runtimeEpoch = "9" as RuntimeEpoch;
    if (guard === "session")
      page.currentSessionId = "other" as SageAgentSessionId;
    render(
      <SubagentSurface
        page={page}
        projectGeneration="3"
        itemId="spawn"
        agentKey={guard === "child" ? "foreign" : "child"}
      />,
    );
    expect(readChild).not.toHaveBeenCalled();
  },
);

it.each(["project", "chat", "generation", "epoch", "session"])(
  "discards late success and failure after %s changes",
  async (ownerPart) => {
    let finish!: (value: unknown) => void;
    let reject!: (error: unknown) => void;
    readChild.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    readChild.mockImplementationOnce(
      () =>
        new Promise((_resolve, fail) => {
          reject = fail;
        }),
    );
    readChild.mockResolvedValueOnce({ kind: "tooLarge" });
    const page = childPage();
    const view = render(
      <SubagentSurface
        page={page}
        projectGeneration="3"
        itemId="spawn"
        agentKey="child"
      />,
    );
    const changed = childPage();
    if (ownerPart === "project")
      changed.projectId = "other" as typeof changed.projectId;
    if (ownerPart === "chat") changed.chatId = "other" as typeof changed.chatId;
    if (ownerPart === "revision")
      changed.projectionRevision = "8" as ProjectionRevision;
    if (ownerPart === "epoch") {
      changed.sessions![0].runtimeEpoch = "9" as RuntimeEpoch;
      changed.turns[0].runtimeEpoch = "9" as RuntimeEpoch;
    }
    if (ownerPart === "session") {
      changed.currentSessionId = "other" as SageAgentSessionId;
      changed.sessions![0].id = "other" as SageAgentSessionId;
      changed.turns[0].sessionId = "other" as SageAgentSessionId;
    }
    const generation = ownerPart === "generation" ? "4" : "3";
    view.rerender(
      <SubagentSurface
        page={changed}
        projectGeneration={generation}
        itemId="spawn"
        agentKey="child"
      />,
    );
    await act(async () => finish(current));
    expect(screen.queryByText("No child activity was captured.")).toBeNull();
    await waitFor(() => expect(readChild).toHaveBeenCalledTimes(2));
    view.rerender(
      <SubagentSurface
        page={{ ...changed, childProjectionEpoch: 10 }}
        projectGeneration={generation}
        itemId="spawn"
        agentKey="child"
      />,
    );
    await act(async () => reject({ kind: "rejected" }));
    expect(
      await screen.findByText(/too large to display/, undefined, {
        timeout: 3_000,
      }),
    ).toBeVisible();
    expect(readChild).toHaveBeenCalledTimes(3);
  },
);

it("drops a pending read when the Session is superseded", async () => {
  let finish!: (value: unknown) => void;
  readChild.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const page = childPage();
  const view = render(
    <SubagentSurface
      page={page}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  view.rerender(
    <SubagentSurface
      page={{
        ...page,
        currentSessionId: "other" as typeof page.currentSessionId,
      }}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  await act(async () => finish(current));
  await waitFor(() =>
    expect(screen.queryByText("No child activity was captured.")).toBeNull(),
  );
  expect(
    screen.getByText(/earlier session and isn’t available here/),
  ).toBeVisible();
  expect(readChild).toHaveBeenCalledTimes(1);
});

function spawnPage(state: string, revision = "7"): AcpChatPage {
  const page = childPage();
  return {
    ...page,
    projectionRevision: revision as ProjectionRevision,
    childProjectionEpoch: Number(revision),
    sessionConfig: {
      configOptions: [
        {
          id: "model",
          name: "Model",
          category: "model",
          type: "select",
          currentValue: "gpt-6-astra",
          options: [{ value: "gpt-6-astra", name: "GPT-6 Astra" }],
        },
        {
          id: "effort",
          name: "Effort",
          category: "thought_level",
          type: "select",
          currentValue: "medium",
          options: [{ value: "medium", name: "Medium" }],
        },
      ],
    },
    turns: [
      {
        ...page.turns[0],
        items: [
          {
            id: "spawn",
            kind: "collaboration",
            createdAt: 1_000,
            updatedAt: 26_000,
            payload: {
              operation: "spawnAgent",
              agentKeys: ["child"],
              agentStates: [["child", state]],
              receiverLabels: ["Count readme"],
            },
          },
        ],
      },
    ],
  } as unknown as AcpChatPage;
}

const text = (id: string, value: string, role = "assistant") => ({
  id,
  role,
  lifecycle: "completed",
  tool_state: null,
  payload: { kind: "text", payload: { text: value } },
});

function childRead(
  turns: { status: string; items: unknown[] }[],
  spawnModel?: unknown,
) {
  return {
    kind: "current",
    ...(spawnModel ? { spawnModel } : {}),
    snapshot: {
      childThreadId: "child",
      parentThreadId: "parent",
      retentionLimited: false,
      turns: turns.map((turn, index) => ({
        id: `child-turn-${index}`,
        ...turn,
      })),
    },
  };
}

it("refreshes an open live child on each invalidation epoch without losing or duplicating rows", async () => {
  let finish!: (value: unknown) => void;
  readChild.mockResolvedValueOnce(
    childRead([
      {
        status: "inProgress",
        items: [
          text("prompt", "Count the README lines", "user"),
          text("a", "Step A"),
        ],
      },
    ]),
  );
  readChild.mockImplementationOnce(
    () => new Promise((resolve) => (finish = resolve)),
  );
  const view = render(
    <SubagentSurface
      page={spawnPage("running")}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  await waitFor(() => expect(screen.getByText("Step A")).toBeVisible());
  expect(screen.getByText("Count the README lines")).toBeVisible();
  view.rerender(
    <SubagentSurface
      page={spawnPage("running", "8")}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  await waitFor(() => expect(readChild).toHaveBeenCalledTimes(2), {
    timeout: 3_000,
  });
  expect(readChild.mock.lastCall?.[1].request).not.toHaveProperty(
    "expectedProjectionRevision",
  );
  expect(screen.getByText("Step A")).toBeVisible();
  expect(screen.queryByText(/Loading child transcript/)).toBeNull();
  await act(async () =>
    finish(
      childRead([
        {
          status: "completed",
          items: [text("a", "Step A"), text("b", "Step B")],
        },
        { status: "inProgress", items: [text("b", "Step B")] },
      ]),
    ),
  );
  expect(screen.getAllByText("Step B")).toHaveLength(1);
  expect(screen.getByText("Step A")).toBeVisible();
});

it("keeps a finished child readable and stops refreshing once it settles", async () => {
  readChild.mockResolvedValueOnce(
    childRead([
      { status: "completed", items: [text("a", "Both counts done")] },
    ]),
  );
  readChild.mockRejectedValue({
    kind: "conflict",
    resource: "projectionRevision",
  });
  const view = render(
    <SubagentSurface
      page={spawnPage("completed")}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  expect(await screen.findByText("Both counts done")).toBeVisible();
  view.rerender(
    <SubagentSurface
      page={spawnPage("completed", "9")}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  await new Promise((resolve) => setTimeout(resolve, 1_200));
  expect(readChild).toHaveBeenCalledTimes(1);
  expect(screen.getByText("Both counts done")).toBeVisible();
  expect(screen.getByText("Worked for 25s")).toBeVisible();
});

it("offers Copy under a settled child's answer and only for that answer", async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  readChild.mockResolvedValueOnce(
    childRead([
      {
        status: "completed",
        items: [
          text("a", "Counting first"),
          text("b", "README.md has 2 lines."),
        ],
      },
    ]),
  );
  render(
    <SubagentSurface
      page={spawnPage("completed")}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  expect(await screen.findByText("README.md has 2 lines.")).toBeVisible();
  const actions = screen.getAllByRole("group", { name: "Message actions" });
  expect(actions).toHaveLength(1);
  await act(async () => {
    within(actions[0]).getByRole("button", { name: "Copy" }).click();
  });
  expect(writeText).toHaveBeenCalledWith("README.md has 2 lines.");
  expect(screen.queryByRole("button", { name: "More actions" })).toBeNull();
  vi.unstubAllGlobals();
});

it("offers no Copy while the child is still working", async () => {
  readChild.mockResolvedValueOnce(
    childRead([{ status: "inProgress", items: [text("a", "Still counting")] }]),
  );
  render(
    <SubagentSurface
      page={spawnPage("running")}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  expect(await screen.findByText("Still counting")).toBeVisible();
  expect(screen.queryByRole("group", { name: "Message actions" })).toBeNull();
});

it.each([
  [256, false, true],
  [257, false, false],
  [2, true, false],
] as const)(
  "only copies the actual final child row when all %i rows are retained (%s)",
  async (count, retentionLimited, copyable) => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    try {
      const result = childRead([
        {
          status: "completed",
          items: Array.from({ length: count }, (_, index) =>
            text(`answer-${index}`, `Answer ${index}`),
          ),
        },
      ]);
      result.snapshot.retentionLimited = retentionLimited;
      readChild.mockResolvedValueOnce(result);
      render(
        <SubagentSurface
          page={spawnPage("completed")}
          projectGeneration="3"
          itemId="spawn"
          agentKey="child"
        />,
      );
      expect(await screen.findByText("Answer 0")).toBeVisible();
      const copy = screen.queryByRole("button", { name: "Copy" });
      if (copyable) {
        expect(copy).not.toBeNull();
        await act(async () => copy!.click());
        expect(writeText).toHaveBeenCalledWith("Answer 255");
      } else expect(copy).toBeNull();
    } finally {
      vi.unstubAllGlobals();
    }
  },
);

it("keeps the last full read when a later refresh is stale", async () => {
  readChild.mockResolvedValueOnce(
    childRead([{ status: "inProgress", items: [text("a", "Still counting")] }]),
  );
  readChild.mockRejectedValue({
    kind: "conflict",
    resource: "projectionRevision",
  });
  const view = render(
    <SubagentSurface
      page={spawnPage("running")}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  expect(await screen.findByText("Still counting")).toBeVisible();
  view.rerender(
    <SubagentSurface
      page={spawnPage("running", "8")}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  await waitFor(() => expect(readChild).toHaveBeenCalledTimes(2), {
    timeout: 3_000,
  });
  await act(async () => undefined);
  expect(screen.getByText("Still counting")).toBeVisible();
  expect(screen.queryByText(/read is stale/)).toBeNull();
});

const live = (epoch: string) => (
  <SubagentSurface
    page={spawnPage("running", epoch)}
    projectGeneration="3"
    itemId="spawn"
    agentKey="child"
  />
);
const sleep = (ms: number) =>
  act(() => new Promise((resolve) => setTimeout(resolve, ms)));

it("continuous child activity reads about once a second, one read at a time", async () => {
  let inFlight = 0;
  let overlapped = false;
  const starts: number[] = [];
  readChild.mockImplementation(async () => {
    starts.push(performance.now());
    inFlight += 1;
    overlapped ||= inFlight > 1;
    await new Promise((resolve) => setTimeout(resolve, 150));
    inFlight -= 1;
    return childRead([
      { status: "inProgress", items: [text("a", `Step ${starts.length}`)] },
    ]);
  });
  const view = render(live("7"));
  expect(await screen.findByText("Step 1")).toBeVisible();
  for (let epoch = 8; epoch < 26; epoch += 1) {
    view.rerender(live(String(epoch)));
    await sleep(200);
  }
  expect(starts.length).toBeGreaterThanOrEqual(4);
  expect(starts.length).toBeLessThanOrEqual(6);
  for (let index = 1; index < starts.length; index += 1)
    expect(starts[index] - starts[index - 1]).toBeGreaterThanOrEqual(950);
  expect(overlapped).toBe(false);
  const before = starts.length;
  await sleep(1_300);
  expect(starts.length).toBeLessThanOrEqual(before + 1);
  await sleep(1_200);
  expect(starts.length).toBeLessThanOrEqual(before + 1);
}, 15_000);

it("a fast failure after a slow good read never discards it", async () => {
  let finish!: (value: unknown) => void;
  readChild.mockImplementationOnce(
    () => new Promise((resolve) => (finish = resolve)),
  );
  readChild.mockRejectedValue({ kind: "rejected" });
  const view = render(live("7"));
  view.rerender(live("8"));
  await sleep(1_200);
  expect(readChild).toHaveBeenCalledTimes(1);
  await act(async () =>
    finish(childRead([{ status: "inProgress", items: [text("a", "Slow")] }])),
  );
  expect(screen.getByText("Slow")).toBeVisible();
  await waitFor(() => expect(readChild).toHaveBeenCalledTimes(2), {
    timeout: 2_000,
  });
  await act(async () => undefined);
  expect(screen.getByText("Slow")).toBeVisible();
  expect(screen.queryByText(/read was rejected/)).toBeNull();
}, 10_000);

it.each([
  [{ model: "gpt-6-astra", reasoningEffort: "medium" }, "GPT-6 Astra · Medium"],
  [{ model: "unlisted-model" }, "unlisted-model"],
  [undefined, null],
  [{ model: "bad\nmodel" }, null],
])(
  "labels the child header with only the wire's model %#",
  async (spawnModel, label) => {
    readChild.mockResolvedValue(
      childRead(
        [{ status: "completed", items: [text("a", "Done")] }],
        spawnModel,
      ),
    );
    const { container } = render(
      <SubagentSurface
        page={spawnPage("completed")}
        projectGeneration="3"
        itemId="spawn"
        agentKey="child"
      />,
    );
    expect(await screen.findByText("Done", { selector: "p" })).toBeVisible();
    expect(
      screen.getByRole("heading", { level: 1, name: "Count readme" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "Back to subagents" }),
    ).toBeNull();
    expect(container.querySelector(".subagent-avatar")).toBeNull();
    const model = container.querySelector(".subagent-surface__model");
    if (label) expect(model).toHaveTextContent(label);
    else expect(model).toBeNull();
    expect(screen.queryByRole("status")).toBeNull();
  },
);

it("a child-only notice re-reads the open child without a parent page change", async () => {
  readChild.mockResolvedValueOnce(
    childRead([{ status: "inProgress", items: [text("a", "Step A")] }]),
  );
  readChild.mockResolvedValue(
    childRead([{ status: "inProgress", items: [text("b", "Step B")] }]),
  );
  render(live("7"));
  await waitFor(() => expect(screen.getByText("Step A")).toBeVisible());
  await waitFor(() => expect(childNotices.has("project/chat")).toBe(true));
  act(() => childNotices.get("project/chat")!(1_000));
  expect(
    await screen.findByText("Step B", undefined, { timeout: 2_000 }),
  ).toBeVisible();
  expect(readChild).toHaveBeenCalledTimes(2);
}, 10_000);

it("the first child read waits until child notices are subscribed", async () => {
  let open!: () => void;
  desktop.runtime = true;
  subscribeGate.wait = new Promise((resolve) => (open = resolve));
  readChild.mockResolvedValue(
    childRead([{ status: "inProgress", items: [text("a", "Step A")] }]),
  );
  render(live("7"));
  await act(async () => {});
  expect(readChild).not.toHaveBeenCalled();
  await act(async () => open());
  await waitFor(() => expect(screen.getByText("Step A")).toBeVisible());
  expect(childNotices.has("project/chat")).toBe(true);
  expect(readChild).toHaveBeenCalledTimes(1);
});

/**
 * A spawn row of a parent turn that has ended, closed with that turn and
 * never rewritten since; the parent projection reports its child's state.
 */
function spawnFromEndedTurn(
  revision: string,
  turnState = "completed",
  agentState = "running",
  untimed = false,
) {
  const page = spawnPage(agentState, revision);
  const [turn] = page.turns;
  return {
    ...page,
    turns: [
      {
        ...turn,
        state: turnState,
        items: turn.items.map((item) => ({
          ...item,
          lifecycle: turnState === "running" ? "started" : "cancelled",
          ...(untimed
            ? { payload: { ...item.payload, untimedAgents: ["child"] } }
            : {}),
          projectId: "project",
          chatId: "chat",
          sessionId: "session",
        })),
      },
    ],
  } as unknown as AcpChatPage;
}

it.each([
  ["interrupted", "Stopped", false],
  ["errored", "Failed", true],
  ["unknown", "Outcome unavailable", false],
])(
  "moves a child of an ended spawn turn to done once the parent projection settles it as %s",
  (state, shown, untimed) => {
    const view = (page: AcpChatPage) => {
      const agents = projectRecentAgents(page, page.chatId);
      return (
        <AgentTaskSubagentSummary
          recentAgents={agents}
          onSelect={() => undefined}
        />
      );
    };
    const runningPage = spawnFromEndedTurn("7");
    const { rerender } = render(view(runningPage));
    const section = screen.getByRole("region", { name: "Subagents" });
    expect(
      within(section).getByLabelText("Recent subagents working: 1"),
    ).toBeInTheDocument();
    const settledPage = spawnFromEndedTurn("8", "completed", state, untimed);
    rerender(view(settledPage));
    expect(
      within(screen.getByRole("region", { name: "Subagents" })).getByText(
        shown,
      ),
    ).toBeInTheDocument();
    expect(
      within(screen.getByRole("region", { name: "Subagents" })).getByLabelText(
        "Recent subagents working: 0",
      ),
    ).toBeInTheDocument();
    // A child is timed only by an end time its parent projection knows.
    const recent = projectRecentAgents(settledPage, settledPage.chatId);
    const times = subagentTimes(settledPage, recent);
    const timed = recent[0].status !== "unknown" && times.has(recent[0].id);
    expect(timed).toBe(!untimed && state !== "unknown");
    expect(readChild).not.toHaveBeenCalled();
  },
);

it.each([
  ["an ended", "completed", "completed", false, "Worked for 25s"],
  ["an untimed", "completed", "completed", true, null],
  ["a lost", "completed", "unknown", false, null],
  ["a live", "running", "running", false, /Working for/],
])(
  "times the header of a child of %s parent turn by the state its parent projection reports",
  async (_name, turnState, agentState, untimed, duration) => {
    readChild.mockResolvedValue(
      childRead([{ status: "completed", items: [text("a", "All counted")] }]),
    );
    const { container } = render(
      <SubagentSurface
        page={spawnFromEndedTurn("7", turnState, agentState, untimed)}
        projectGeneration="3"
        itemId="spawn"
        agentKey="child"
      />,
    );
    expect(await screen.findByText("All counted")).toBeVisible();
    await act(async () => undefined);
    const header = container.querySelector(".subagent-surface__duration");
    if (duration) {
      expect(header).toHaveTextContent(duration);
      expect(header?.classList.contains("acp-live-shimmer")).toBe(
        agentState === "running",
      );
    } else expect(header).toBeNull();
    expect(readChild).toHaveBeenCalledTimes(1);
  },
);

it("collapses intermediate tool steps behind Worked for Ns toggle above the final answer", async () => {
  readChild.mockResolvedValue(
    childRead([
      {
        status: "completed",
        items: [
          {
            id: "tool-1",
            lifecycle: "completed",
            tool_state: "completed",
            payload: {
              kind: "toolCall",
              payload: {
                category: "execute",
                label: "Check files",
                inputSummary: "rg App",
                outputSummary: "Found App",
                locations: [],
                execution: {
                  cwd: null,
                  exitCode: 0,
                  outputTruncated: false,
                },
              },
            },
          },
          text("final-answer", "## Root Layout"),
        ],
      },
    ]),
  );
  render(
    <SubagentSurface
      page={spawnFromEndedTurn("7", "completed", "completed", false)}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  expect(await screen.findByText("Root Layout")).toBeVisible();
  const toggle = screen.getByRole("button", { name: "Worked for 25s" });
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(screen.queryByText("Ran rg App")).toBeNull();
  fireEvent.click(toggle);
  expect(toggle).toHaveAttribute("aria-expanded", "true");
  expect(document.querySelector(".acp-activity-card")).toBeNull();
  expect(screen.getByText("Ran rg App")).toBeVisible();
  const rollup = document.querySelector<HTMLDetailsElement>(
    '.acp-tool-rollup[data-activity-kind="execute"]',
  )!;
  rollup.open = true;
  fireEvent(rollup, new Event("toggle"));
  expect(screen.getByRole("group", { name: "Check files" })).toBeVisible();
  expect(screen.getByText("$ rg App")).toBeVisible();
});

it("keeps initial user prompt bubble above collapsible work and answer actions below", async () => {
  readChild.mockResolvedValueOnce(
    childRead([
      {
        status: "completed",
        items: [
          text("prompt", "Inspect title bar layout", "user"),
          {
            id: "tool-1",
            lifecycle: "completed",
            tool_state: "completed",
            payload: {
              kind: "toolCall",
              payload: {
                category: "read",
                label: "Read TitleBar.tsx",
                inputSummary: "TitleBar.tsx",
                outputSummary: null,
                locations: [],
                execution: null,
              },
            },
          },
          text("final-answer", "The toggle is aligned on the right."),
        ],
      },
    ]),
  );
  const { container } = render(
    <SubagentSurface
      page={spawnFromEndedTurn("7", "completed", "completed", false)}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  expect(
    await screen.findByText("The toggle is aligned on the right."),
  ).toBeVisible();
  const promptEl = screen.getByText("Inspect title bar layout");
  expect(promptEl.closest(".acp-message--user")).not.toBeNull();
  const workEl = container.querySelector(".chat-transcript-work")!;
  expect(
    promptEl.compareDocumentPosition(workEl) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  expect(screen.getByRole("button", { name: "Copy" })).toBeVisible();
});

it("makes Worked for toggle interactive even when a settled child has only tool calls and omits fake chevron when no tools exist", async () => {
  readChild.mockResolvedValueOnce(
    childRead([
      {
        status: "completed",
        items: [
          text("prompt", "Audit IPC access control", "user"),
          {
            id: "tool-1",
            lifecycle: "completed",
            tool_state: "completed",
            payload: {
              kind: "toolCall",
              payload: {
                category: "execute",
                label: "Check IPC",
                inputSummary: "rg invoke",
                outputSummary: "ok",
                locations: [],
                execution: { cwd: null, exitCode: 0, outputTruncated: false },
              },
            },
          },
        ],
      },
    ]),
  );
  const { unmount } = render(
    <SubagentSurface
      page={spawnFromEndedTurn("7", "completed", "completed", false)}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  const toggle = await screen.findByRole("button", { name: "Worked for 25s" });
  expect(toggle).toHaveAttribute("aria-expanded", "true");
  expect(screen.getByText("Ran rg invoke")).toBeVisible();
  fireEvent.click(toggle);
  expect(toggle).toHaveAttribute("aria-expanded", "false");
  expect(screen.queryByText("Ran rg invoke")).toBeNull();
  fireEvent.click(toggle);
  expect(toggle).toHaveAttribute("aria-expanded", "true");
  expect(screen.getByText("Ran rg invoke")).toBeVisible();
  unmount();

  readChild.mockResolvedValueOnce(
    childRead([{ status: "completed", items: [text("a", "Direct reply")] }]),
  );
  const { container } = render(
    <SubagentSurface
      page={spawnFromEndedTurn("8", "completed", "completed", false)}
      projectGeneration="3"
      itemId="spawn"
      agentKey="child"
    />,
  );
  expect(await screen.findByText("Direct reply")).toBeVisible();
  const row = container.querySelector(".subagent-surface__duration--row")!;
  expect(row).toHaveTextContent("Worked for 25s");
  expect(row.querySelector("svg")).toBeNull();
});
