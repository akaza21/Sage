import { describe, expect, it } from "vitest";
import type { AcpChatPage, AcpItem } from "../../domain/acp";
import {
  MAX_PROGRESS_STEPS,
  projectTaskProgress,
  projectTaskResources,
} from "./taskResourceProjection";

function makePlanItem(
  id: string,
  turnId: string,
  entries: readonly {
    label: string;
    state: "pending" | "inProgress" | "completed" | "failed" | "skipped";
  }[],
): AcpItem {
  return {
    id,
    projectId: "proj-1",
    chatId: "chat-1",
    sessionId: "sess-1",
    turnId,
    runtimeEpoch: "1",
    ordinal: 1,
    origin: "primary",
    activityId: null,
    lifecycle: "completed",
    revision: "1",
    createdAt: 100,
    updatedAt: 200,
    terminalAt: 200,
    kind: "plan",
    toolState: null,
    payload: { entries },
  } as unknown as AcpItem;
}

function makePage(turns: AcpChatPage["turns"]): AcpChatPage {
  return {
    projectId: "proj-1",
    chatId: "chat-1",
    title: "Build Overview Tasks",
    projectionRevision: "1",
    currentSessionId: "sess-1",
    sessions: [
      {
        id: "sess-1",
        ordinal: 0,
        bindingId: "claude-code",
        modelId: "claude-sonnet-4-5",
      },
    ],
    turns,
    nextCursor: null,
  } as unknown as AcpChatPage;
}

describe("projectTaskProgress", () => {
  it("extracts unified steps, currentStepNumber, and originating turnIds across turns", () => {
    const page = makePage([
      {
        id: "turn-1",
        sessionId: "sess-1",
        items: [
          makePlanItem("plan-1", "turn-1", [
            { label: "Inspect codebase", state: "inProgress" },
            { label: "Implement feature", state: "pending" },
            { label: "Run gates", state: "pending" },
          ]),
        ],
        browserOperations: [],
      } as never,
      {
        id: "turn-2",
        sessionId: "sess-1",
        items: [
          makePlanItem("plan-2", "turn-2", [
            { label: "Inspect codebase", state: "completed" },
            { label: "Implement feature", state: "inProgress" },
            { label: "Run gates", state: "pending" },
          ]),
        ],
        browserOperations: [],
      } as never,
    ]);

    const summary = projectTaskProgress(page, "chat-1");
    expect(summary.totalCount).toBe(3);
    expect(summary.completedCount).toBe(1);
    expect(summary.currentStepNumber).toBe(2);
    expect(summary.allCompleted).toBe(false);
    expect(summary.hasFailed).toBe(false);
    expect(summary.steps.map((s) => [s.label, s.status, s.turnId])).toEqual([
      ["Inspect codebase", "completed", "turn-2"],
      ["Implement feature", "inProgress", "turn-2"],
      ["Run gates", "pending", "turn-1"],
    ]);
  });

  it("marks allCompleted when every step finishes (including skipped)", () => {
    const page = makePage([
      {
        id: "turn-1",
        sessionId: "sess-1",
        items: [
          makePlanItem("plan-1", "turn-1", [
            { label: "Step one", state: "completed" },
            { label: "Step two", state: "skipped" },
          ]),
        ],
        browserOperations: [],
      } as never,
    ]);
    const summary = projectTaskProgress(page, "chat-1");
    expect(summary.allCompleted).toBe(true);
    expect(summary.completedCount).toBe(2);
    expect(summary.totalCount).toBe(2);
    expect(summary.currentStepNumber).toBe(2);
  });

  it("bounds projected steps strictly to MAX_PROGRESS_STEPS (100)", () => {
    const entries = Array.from({ length: 140 }, (_, i) => ({
      label: `Task ${i + 1}`,
      state: i < 10 ? ("completed" as const) : ("pending" as const),
    }));
    const page = makePage([
      {
        id: "turn-1",
        sessionId: "sess-1",
        items: [makePlanItem("plan-big", "turn-1", entries)],
        browserOperations: [],
      } as never,
    ]);
    const summary = projectTaskProgress(page, "chat-1");
    expect(summary.steps).toHaveLength(MAX_PROGRESS_STEPS);
    expect(summary.totalCount).toBe(MAX_PROGRESS_STEPS);
    expect(summary.completedCount).toBe(10);
  });

  it("projects harness-agnostic sessionContext with model, skills, MCP servers, and tool capabilities", () => {
    const page = makePage([
      {
        id: "turn-1",
        sessionId: "sess-1",
        command: { name: "review", source: "skill" },
        items: [
          {
            id: "t1",
            kind: "toolCall",
            toolState: "completed",
            payload: {
              presentation: {
                kind: "mcp",
                label: "query",
                serverLabel: "linear",
                toolLabel: "query",
                argumentsSummary: null,
                resultSummary: null,
              },
              inputSummary: null,
            },
          },
          {
            id: "t2",
            kind: "toolCall",
            toolState: "completed",
            payload: {
              presentation: {
                kind: "execute",
                label: "Run tests",
                summary: null,
                cwd: null,
                exitCode: 0,
                outputTail: null,
                outputTruncated: false,
                resources: [],
                activity: "declaredTest",
              },
              inputSummary: null,
            },
          },
        ],
        browserOperations: [],
      } as never,
    ]);
    const projected = projectTaskResources(page, "chat-1");
    expect(projected.sessionContext).toEqual({
      bindingId: "claude-code",
      modelId: "claude-sonnet-4-5",
      harnesses: [{ bindingId: "claude-code", modelId: "claude-sonnet-4-5" }],
      tools: ["/review", "linear", "Shell"],
    });
  });
});
