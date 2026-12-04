import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  type SubagentPaneTarget,
  useSubagentPaneStore,
} from "../app/subagentPaneStore";
import type { AcpChatPage } from "../domain/acp";
import { subagentAge } from "./SubagentResourceRows";
import { SubagentSurface } from "./SubagentSurface";

const readChild = vi.hoisted(() => vi.fn());
vi.mock("../ports/nativeInvoke", async (importOriginal) => ({
  ...((await importOriginal()) as object),
  invokeNative: readChild,
}));

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  useSubagentPaneStore.getState().clear();
});

describe("SubagentSurface chrome and transcript", () => {
  const owner = {
    projectId: "project",
    chatId: "chat",
    sessionId: "session",
  } as unknown as SubagentPaneTarget["owner"];
  const spawn = (id: string, name: string, state: string, at: number) => ({
    ...owner,
    id: `spawn-${id}`,
    kind: "collaboration",
    createdAt: at,
    updatedAt: at,
    payload: {
      operation: "spawnAgent",
      receiverLabels: [name],
      agentKeys: [id],
      agentStates: [[id, state]],
    },
  });
  const finish = (id: string, at: number) => ({
    ...owner,
    id: `done-${id}`,
    kind: "collaboration",
    createdAt: at,
    updatedAt: at,
    payload: {
      operation: "completed",
      label: "Subagent",
      receiverLabels: [],
      agentKey: id,
      agentKeys: [],
      agentStates: [],
    },
  });
  const page = (items: unknown[]) =>
    ({
      ...owner,
      currentSessionId: "session",
      sessions: [],
      turns: [{ id: "turn", sessionId: "session", activities: [], items }],
    }) as unknown as AcpChatPage;

  it("formats active seconds, settled `just now`, then minutes, hours and days", () => {
    expect(subagentAge(10_000, 10_400, true)).toBe("0s");
    expect(subagentAge(10_000, 69_000, true)).toBe("59s");
    expect(subagentAge(10_000, 20_000, false)).toBe("just now");
    expect(subagentAge(0, 5 * 60_000, false)).toBe("5m");
    expect(subagentAge(0, 5 * 60_000, true)).toBe("5m");
    expect(subagentAge(0, 3 * 3_600_000, false)).toBe("3h");
    expect(subagentAge(0, 49 * 3_600_000, false)).toBe("2d");
    expect(subagentAge(5_000, 1_000, true)).toBe("0s");
  });

  it("renders clean header with Full View toggle, no Back arrow, no starburst, and no fake composer", () => {
    const toggle = vi.fn();
    const current = page([
      spawn("math", "Code Summarizer", "completed", 1_000),
      finish("math", 9_000),
    ]);
    const { container, rerender } = render(
      <SubagentSurface
        page={current}
        itemId="spawn-math"
        agentKey="math"
        maximized={false}
        onToggleFullView={toggle}
      />,
    );
    expect(
      screen.getByRole("heading", { level: 1, name: "Code Summarizer" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "Back to subagents" }),
    ).toBeNull();
    expect(container.querySelector(".subagent-avatar")).toBeNull();
    expect(container.querySelector(".acp-subagent-row__glyph")).toBeNull();
    expect(container.querySelector("textarea, input")).toBeNull();
    expect(container.querySelector("ol, small")).toBeNull();

    const fullView = screen.getByRole("button", { name: "Full View" });
    expect(fullView).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(fullView);
    expect(toggle).toHaveBeenCalledOnce();

    rerender(
      <SubagentSurface
        page={current}
        itemId="spawn-math"
        agentKey="math"
        maximized
        onToggleFullView={toggle}
      />,
    );
    expect(
      screen.getByRole("button", { name: "Exit Full View" }),
    ).toHaveAttribute("aria-pressed", "true");
  });

  it("renders captured child activity as clean collapsible rows without numbered small tags", () => {
    const current = {
      ...owner,
      currentSessionId: "session",
      sessions: [],
      turns: [
        {
          id: "turn",
          sessionId: "session",
          activities: [
            {
              id: "act-child",
              kind: "subagent",
              label: "Child",
              parentItemId: "spawn-math",
            },
          ],
          items: [
            spawn("math", "Count math", "completed", 1_000),
            finish("math", 9_000),
            {
              id: "child-tool",
              kind: "toolCall",
              lifecycle: "completed",
              activityId: "act-child",
              payload: {
                presentation: {
                  kind: "read",
                  label: "Read src/App.tsx",
                  activityId: "act-child",
                },
              },
            },
          ],
        },
      ],
    } as unknown as AcpChatPage;
    const { container } = render(
      <SubagentSurface page={current} itemId="spawn-math" agentKey="math" />,
    );
    expect(container.querySelector("ol, li, small")).toBeNull();
    const toggle = screen.getByRole("button", { name: /Worked for 8s/ });
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(container.querySelector(".acp-activity-card")).toBeNull();
    const rollup =
      container.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
    expect(rollup).not.toBeNull();
    expect(screen.getByText("Explored files")).toBeVisible();
    rollup.open = true;
    fireEvent(rollup, new Event("toggle"));
    expect(screen.getByText("Read src/App.tsx")).toBeVisible();
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText("Explored files")).toBeNull();
  });
});

describe("SubagentSurface", () => {
  it.each(["session", "invocation"])(
    "does not relabel a selected native child when its key is reused by another %s",
    (scope) => {
      readChild.mockClear();
      const identity = {
        projectId: "project",
        chatId: "chat",
        sessionId: "session-a",
      };
      const spawn = (id: string, name: string, sessionId = "session-a") => ({
        ...identity,
        id,
        sessionId,
        kind: "collaboration",
        payload: {
          operation: "spawnAgent",
          receiverLabels: [name],
          agentKeys: ["private-reused"],
          agentStates: [["private-reused", "running"]],
        },
      });
      const native = (id: string, operation: string, label: string) => ({
        ...identity,
        id,
        kind: "collaboration",
        payload: {
          operation,
          label,
          receiverLabels: [],
          agentKey: "private-reused",
          agentKeys: [],
          agentStates: [],
        },
      });
      const first = {
        id: "turn-a",
        sessionId: "session-a",
        activities: [],
        items: [
          spawn("spawn-a", "Reviewer"),
          native("started-a", "started", "Reviewer"),
        ],
      };
      const second = {
        id: "turn-b",
        sessionId: "session-b",
        activities: [],
        items: [spawn("spawn-b", "Builder", "session-b")],
      };
      const page = {
        ...identity,
        currentSessionId: scope === "session" ? "session-b" : "session-a",
        sessions: [],
        turns:
          scope === "session"
            ? [first, second]
            : [
                {
                  ...first,
                  items: [
                    ...first.items,
                    native("done-a", "completed", "Subagent"),
                    spawn("spawn-b", "Builder"),
                  ],
                },
              ],
      } as unknown as AcpChatPage;
      render(
        <SubagentSurface
          page={page}
          itemId="started-a"
          agentKey="private-reused"
        />,
      );
      expect(screen.getByRole("heading", { name: "Reviewer" })).toBeVisible();
      if (scope === "session")
        expect(screen.getByText(/from an earlier session/)).toBeVisible();
      else expect(screen.queryByText(/^Working for/)).toBeNull();
      expect(readChild).not.toHaveBeenCalled();
    },
  );
  it("preserves the retained name and done state when opening a bound terminal activity", () => {
    readChild.mockClear();
    const identity = {
      projectId: "project",
      chatId: "chat",
      sessionId: "session",
    };
    const page = {
      ...identity,
      currentSessionId: "session",
      sessions: [],
      turns: [
        {
          id: "turn",
          sessionId: "session",
          items: [
            {
              ...identity,
              id: "spawn",
              kind: "collaboration",
              payload: {
                operation: "spawnAgent",
                receiverLabels: ["Reviewer"],
                agentKeys: ["private-child"],
                agentStates: [["private-child", "completed"]],
              },
            },
            {
              ...identity,
              id: "native",
              kind: "collaboration",
              payload: {
                operation: "completed",
                receiverLabels: [],
                agentKey: "private-child",
                agentKeys: [],
                agentStates: [],
                label: "Subagent",
              },
            },
          ],
          activities: [],
        },
      ],
    } as unknown as AcpChatPage;
    render(
      <SubagentSurface page={page} itemId="native" agentKey="private-child" />,
    );
    expect(screen.getByRole("heading", { name: "Reviewer" })).toBeVisible();
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.queryByText(/^Working for/)).toBeNull();
    expect(readChild).not.toHaveBeenCalled();
  });
  it("uses the generic role for an explicitly selected unnamed child without reading", () => {
    readChild.mockClear();
    const page = {
      projectId: "project",
      chatId: "chat",
      currentSessionId: "session",
      sessions: [],
      turns: [
        {
          id: "turn",
          sessionId: "session",
          items: [
            {
              id: "spawn",
              kind: "collaboration",
              payload: {
                operation: "spawnAgent",
                receiverLabels: [""],
                agentKeys: ["private-child"],
                agentStates: [["private-child", "running"]],
              },
            },
          ],
          activities: [],
        },
      ],
    } as unknown as AcpChatPage;
    render(
      <SubagentSurface page={page} itemId="spawn" agentKey="private-child" />,
    );
    expect(screen.getByRole("heading", { name: "Subagent" })).toBeVisible();
    expect(readChild).not.toHaveBeenCalled();
  });
  it("shows an attributed current child through read-only chat rows", async () => {
    readChild.mockResolvedValue({
      kind: "current",
      snapshot: {
        childThreadId: "secret",
        parentThreadId: "parent",
        retentionLimited: true,
        turns: [
          {
            id: "native-turn",
            status: "completed",
            items: [
              {
                id: "answer",
                role: "assistant",
                lifecycle: "completed",
                tool_state: null,
                payload: { kind: "text", payload: { text: "Child answer" } },
              },
              {
                id: "compact",
                lifecycle: "completed",
                tool_state: null,
                payload: { kind: "compactionNotice", payload: {} },
              },
            ],
          },
        ],
      },
    });
    const page = {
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
                agentKey: "secret",
                receiverLabels: ["Reviewer"],
                agentStates: [],
              },
            },
          ],
          activities: [],
        },
      ],
    } as unknown as AcpChatPage;
    render(
      <SubagentSurface
        page={page}
        projectGeneration="3"
        itemId="spawn"
        agentKey="secret"
      />,
    );
    expect(screen.getByText(/Loading child transcript/)).toBeVisible();
    expect(await screen.findByText("Child answer")).toBeVisible();
    expect(screen.getByText("Context automatically compacted")).toBeVisible();
    expect(screen.getByText(/Some later child activity/)).toBeVisible();
    expect(readChild).toHaveBeenCalledWith("get_acp_child_transcript", {
      request: expect.objectContaining({
        itemId: "spawn",
        agentKey: "secret",
      }),
    });
  });

  it("shows retained tools and neutral legacy text from a stopped current Session", async () => {
    readChild.mockResolvedValue({
      kind: "fromEarlierSession",
      snapshot: {
        childThreadId: "secret",
        parentThreadId: "parent",
        retentionLimited: false,
        turns: [
          {
            id: "child-turn",
            status: "completed",
            items: [
              {
                id: "old-text",
                lifecycle: "completed",
                tool_state: null,
                payload: { kind: "text", payload: { text: "Legacy note" } },
              },
              {
                id: "reason",
                lifecycle: "completed",
                tool_state: null,
                payload: {
                  kind: "thoughtSummary",
                  payload: { summary: "Reviewing" },
                },
              },
              {
                id: "plan",
                lifecycle: "completed",
                tool_state: null,
                payload: {
                  kind: "plan",
                  payload: { summary: "Inspect child output" },
                },
              },
              {
                id: "cmd",
                lifecycle: "completed",
                tool_state: "completed",
                payload: {
                  kind: "toolCall",
                  payload: {
                    category: "execute",
                    label: "Check files",
                    inputSummary: "rg TODO",
                    outputSummary: "No matches",
                    locations: [],
                    execution: {
                      cwd: null,
                      exitCode: 1,
                      outputTruncated: false,
                    },
                  },
                },
              },
              {
                id: "file",
                lifecycle: "completed",
                tool_state: null,
                payload: {
                  kind: "fileChangeDiff",
                  payload: {
                    summary: "Updated file",
                    resource: {
                      kind: "unavailable",
                      reason: "missing",
                      label: "File location unavailable",
                    },
                    additions: 2,
                    deletions: 1,
                    operation: "updated",
                  },
                },
              },
            ],
          },
        ],
      },
    });
    const page = {
      projectId: "project",
      chatId: "chat",
      projectionRevision: "7",
      currentSessionId: "session",
      sessions: [
        {
          id: "session",
          runtimeEpoch: null,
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
                agentKeys: ["secret"],
                receiverLabels: ["Reviewer"],
                agentStates: [],
              },
            },
          ],
          activities: [],
        },
      ],
    } as unknown as AcpChatPage;
    render(
      <SubagentSurface
        page={page}
        projectGeneration="3"
        itemId="spawn"
        agentKey="secret"
      />,
    );
    expect(await screen.findByText("From an earlier session")).toBeVisible();
    expect(screen.getByText("Legacy note")).toBeVisible();
    // Settled reasoning folds into a closed "Thought" row.
    expect(screen.getByText("Reviewing")).not.toBeVisible();
    const plan = await screen.findByRole("region", { name: "Agent plan" });
    expect(plan).toHaveAttribute("data-activity-kind", "plan");
    expect(within(plan).getByRole("status")).toHaveTextContent(
      "1 of 1 complete",
    );
    const rollup = document.querySelector<HTMLDetailsElement>(
      '.acp-tool-rollup[data-activity-kind="execute"]',
    )!;
    expect(rollup).not.toBeNull();
    expect(document.querySelector(".acp-activity-card")).toBeNull();
    rollup.open = true;
    fireEvent(rollup, new Event("toggle"));
    expect(screen.getByRole("group", { name: "Check files" })).toBeVisible();
    expect(screen.getByText("$ rg TODO")).toBeVisible();
    expect(screen.getByText("Updated file")).toBeVisible();
    expect(document.querySelector('[data-item-id="file"]')).toBeInTheDocument();
    expect(document.querySelector('[data-acp-item-id="file"]')).toBeNull();
  });

  it("discards a previous child's late read after selection changes", async () => {
    let complete!: (value: unknown) => void;
    readChild.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          complete = resolve;
        }),
    );
    readChild.mockResolvedValueOnce({ kind: "tooLarge" });
    const page = {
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
          items: ["a", "b"].map((id) => ({
            id,
            kind: "collaboration",
            payload: {
              agentKeys: [id],
              receiverLabels: ["Reviewer"],
              agentStates: [],
            },
          })),
          activities: [],
        },
      ],
    } as unknown as AcpChatPage;
    const view = render(
      <SubagentSurface
        page={page}
        projectGeneration="3"
        itemId="a"
        agentKey="a"
      />,
    );
    view.rerender(
      <SubagentSurface
        page={page}
        projectGeneration="3"
        itemId="b"
        agentKey="b"
      />,
    );
    expect(readChild).toHaveBeenCalledTimes(1);
    complete({
      kind: "current",
      snapshot: {
        childThreadId: "a",
        parentThreadId: "parent",
        retentionLimited: false,
        turns: [],
      },
    });
    expect(await screen.findByText(/too large to display/)).toBeVisible();
    expect(readChild).toHaveBeenCalledTimes(2);
    expect(screen.queryByText("No child activity was captured.")).toBeNull();
  });

  it("does not read a superseded Session", () => {
    readChild.mockClear();
    const page = {
      projectId: "project",
      chatId: "chat",
      currentSessionId: "new",
      sessions: [
        {
          id: "old",
          runtimeEpoch: null,
          capabilities: { childTranscriptRead: true },
        },
      ],
      turns: [
        {
          id: "turn",
          sessionId: "old",
          runtimeEpoch: "2",
          items: [
            {
              id: "spawn",
              kind: "collaboration",
              payload: {
                agentKeys: ["secret"],
                receiverLabels: ["Reviewer"],
                agentStates: [],
              },
            },
          ],
          activities: [],
        },
      ],
    } as unknown as AcpChatPage;
    render(
      <SubagentSurface
        page={page}
        projectGeneration="3"
        itemId="spawn"
        agentKey="secret"
      />,
    );
    expect(
      screen.getByText(/earlier session and isn’t available here/),
    ).toBeVisible();
    expect(readChild).not.toHaveBeenCalled();
  });
  it("keeps the rendered child list within the WebView row budget", async () => {
    readChild.mockResolvedValue({
      kind: "current",
      snapshot: {
        childThreadId: "secret",
        parentThreadId: "parent",
        retentionLimited: false,
        turns: [
          {
            id: "native-turn",
            status: "completed",
            items: Array.from({ length: 257 }, (_, index) => ({
              id: `native-${index}`,
              role: "assistant",
              lifecycle: "completed",
              tool_state: null,
              payload: { kind: "text", payload: { text: `Line ${index}` } },
            })),
          },
        ],
      },
    });
    const page = {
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
                agentKey: "secret",
                receiverLabels: ["Reviewer"],
                agentStates: [],
              },
            },
          ],
          activities: [],
        },
      ],
    } as unknown as AcpChatPage;
    render(
      <SubagentSurface
        page={page}
        projectGeneration="3"
        itemId="spawn"
        agentKey="secret"
      />,
    );
    expect(
      await screen.findByText(/Showing the first 256 retained child items/),
    ).toBeVisible();
    expect(document.querySelectorAll("[data-item-id]")).toHaveLength(256);
    expect(screen.queryByText("Line 256")).toBeNull();
  });
  it("reopens a completed child with its bounded recorded activity", () => {
    const page = {
      chatId: "chat",
      projectId: "project",
      turns: [
        {
          id: "turn",
          sessionId: "session",
          browserOperations: [],
          items: [
            {
              id: "spawn",
              kind: "collaboration",
              payload: {
                operation: "spawnAgent",
                receiverLabels: ["Reviewer"],
                agentKeys: ["secret"],
                agentStates: [["secret", "running"]],
              },
            },
            {
              id: "child",
              kind: "toolCall",
              activityId: "activity-child",
              lifecycle: "completed",
              payload: { presentation: { label: "Review files" } },
            },
            {
              id: "finish",
              kind: "collaboration",
              payload: {
                operation: "wait",
                receiverLabels: ["Reviewer"],
                agentKeys: ["secret"],
                agentStates: [["secret", "completed"]],
              },
            },
          ],
          activities: [{ id: "activity-child", parentItemId: "spawn" }],
        },
      ],
    } as unknown as AcpChatPage;
    render(<SubagentSurface page={page} itemId="spawn" agentKey="secret" />);
    expect(screen.getByLabelText("Review files, Completed")).toBeVisible();
    expect(document.querySelector(".acp-activity-card")).toBeNull();
    expect(screen.queryByText(/^Working for/)).toBeNull();
    expect(screen.getByText("Review files")).toBeVisible();
    expect(screen.getByText("Done")).toBeVisible();
    expect(screen.getByText(/Bounded activity recorded/)).toBeVisible();
  });
  it("reconciles an attributed started row with its later completion", () => {
    const page = {
      projectId: "project",
      chatId: "chat",
      turns: [
        {
          id: "turn",
          sessionId: "session",
          browserOperations: [],
          items: [
            {
              id: "spawn",
              kind: "collaboration",
              payload: {
                operation: "spawnAgent",
                receiverLabels: ["Reviewer"],
                agentKeys: ["secret"],
                agentStates: [["secret", "pendingInit"]],
              },
            },
            {
              id: "started",
              projectId: "project",
              chatId: "chat",
              sessionId: "session",
              kind: "collaboration",
              payload: {
                operation: "started",
                agentKey: "secret",
                receiverLabels: ["Reviewer"],
                agentKeys: ["secret"],
                agentStates: [["secret", "running"]],
              },
            },
            {
              id: "finish",
              kind: "collaboration",
              payload: {
                operation: "wait",
                receiverLabels: ["Reviewer"],
                agentKeys: ["secret"],
                agentStates: [["secret", "completed"]],
              },
            },
          ],
          activities: [],
        },
      ],
    } as unknown as AcpChatPage;
    render(<SubagentSurface page={page} itemId="started" agentKey="secret" />);
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.queryByText(/^Working for/)).toBeNull();
  });
  it("does not call a mixed running/completed group done", () => {
    const page = {
      turns: [
        {
          items: [
            {
              id: "spawn",
              kind: "collaboration",
              payload: {
                receiverLabels: ["A", "B"],
                agentKeys: ["a", "b"],
                agentStates: [
                  ["a", "completed"],
                  ["b", "running"],
                ],
              },
            },
          ],
          activities: [],
        },
      ],
    } as unknown as AcpChatPage;
    render(<SubagentSurface page={page} itemId="spawn" />);
    expect(screen.queryByText(/^Worked for/)).toBeNull();
    expect(screen.queryByText(/when observed/)).toBeNull();
  });
  it("shows only bounded, parented activity and does not imply a full transcript", () => {
    const page = {
      turns: [
        {
          items: [
            {
              id: "spawn",
              kind: "collaboration",
              payload: {
                receiverLabels: ["Reviewer"],
                agentKeys: ["secret"],
                agentStates: [["secret", "running"]],
              },
            },
            {
              id: "child",
              kind: "toolCall",
              activityId: "activity-child",
              lifecycle: "completed",
              payload: { presentation: { label: "Review files" } },
            },
            {
              id: "unrelated",
              kind: "toolCall",
              activityId: "activity-other",
              lifecycle: "completed",
              payload: { presentation: { label: "Unrelated work" } },
            },
          ],
          activities: [
            {
              id: "activity-child",
              parentItemId: "spawn",
              parentActivityId: null,
            },
          ],
        },
      ],
    } as unknown as AcpChatPage;
    render(<SubagentSurface page={page} itemId="spawn" />);
    expect(
      screen.getByRole("heading", { name: "Reviewer" }),
    ).toBeInTheDocument();
    expect(screen.getByText("Review files")).toBeInTheDocument();
    expect(screen.queryByText("Unrelated work")).toBeNull();
    expect(
      screen.getByText(/full child transcript is not available/),
    ).toBeInTheDocument();
    expect(screen.queryByText("secret")).toBeNull();
  });

  it("renders captured Claude Code subagent with parent prompt bubble, real ItemView tools, answer and Copy", () => {
    const page = {
      projectId: "project",
      chatId: "chat",
      currentSessionId: "session",
      sessions: [],
      turns: [
        {
          id: "turn",
          sessionId: "session",
          browserOperations: [],
          activities: [{ id: "act-child", parentItemId: "spawn" }],
          items: [
            {
              id: "spawn",
              kind: "collaboration",
              createdAt: 1_000,
              updatedAt: 1_000,
              payload: {
                operation: "spawnAgent",
                label: "spawnAgent",
                summary: "Audit error notices across harnesses",
                receiverLabels: ["Error Auditor"],
                agentKeys: ["claude-child"],
                agentStates: [["claude-child", "running"]],
              },
            },
            {
              id: "child-cmd",
              kind: "toolCall",
              activityId: "act-child",
              lifecycle: "completed",
              toolState: "completed",
              payload: {
                inputSummary: "rg Notice",
                outputSummary: "Found 3 notices",
                presentation: {
                  kind: "execute",
                  label: "Search notices",
                  summary: "rg Notice",
                  outputTail: "Found 3 notices",
                  resources: [],
                },
              },
            },
            {
              id: "child-answer",
              kind: "text",
              activityId: "act-child",
              lifecycle: "completed",
              payload: {
                role: "assistant",
                text: "All three harnesses surface errors consistently.",
              },
            },
            {
              id: "done",
              kind: "collaboration",
              createdAt: 6_000,
              updatedAt: 6_000,
              payload: {
                operation: "completed",
                label: "Subagent",
                receiverLabels: [],
                agentKey: "claude-child",
                agentKeys: [],
                agentStates: [],
              },
            },
          ],
        },
      ],
    } as unknown as AcpChatPage;
    render(
      <SubagentSurface page={page} itemId="spawn" agentKey="claude-child" />,
    );
    expect(screen.getByText("Error Auditor")).toBeVisible();
    expect(screen.getByText("Done")).toBeVisible();
    const prompt = screen.getByText("Audit error notices across harnesses");
    expect(prompt.closest(".acp-message--user")).not.toBeNull();
    expect(document.querySelector(".acp-activity-card")).toBeNull();
    const rollup = document.querySelector<HTMLDetailsElement>(
      '.acp-tool-rollup[data-activity-kind="execute"]',
    )!;
    expect(rollup).not.toBeNull();
    expect(screen.getByText("Ran rg Notice")).toBeVisible();
    rollup.open = true;
    fireEvent(rollup, new Event("toggle"));
    const outputDisclosure =
      rollup.querySelector<HTMLDetailsElement>(".acp-cmd > details")!;
    expect(outputDisclosure).not.toBeNull();
    outputDisclosure.open = true;
    fireEvent(outputDisclosure, new Event("toggle"));
    expect(screen.getByText("Found 3 notices")).toBeVisible();
    expect(
      screen.getByText("All three harnesses surface errors consistently."),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "Copy" })).toBeVisible();
  });
});
