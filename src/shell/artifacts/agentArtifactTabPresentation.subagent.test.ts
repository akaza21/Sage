import { expect, it } from "vitest";

import type { AcpChatPage, AcpItem } from "../../domain/acp";
import { projectRecentAgents } from "./agentArtifactTabPresentation";
import { invocationOf } from "../agent/SubagentResourceRows";

function event(
  id: string,
  operation: string,
  keys: string[],
  labels: string[],
  states: [string, string][],
  agentKey: string | null = null,
): AcpItem {
  return {
    id,
    kind: "collaboration",
    payload: {
      operation,
      agentKey,
      agentKeys: keys,
      receiverLabels: labels,
      agentStates: states,
    },
  } as unknown as AcpItem;
}

function summary(items: AcpItem[]) {
  const page = {
    projectId: "project",
    chatId: "chat",
    turns: [
      {
        id: "turn",
        sessionId: "session",
        items,
        browserOperations: [],
      },
    ],
  } as unknown as AcpChatPage;
  return projectRecentAgents(page, "chat");
}

it("reconciles each admitted child without duplicating counts or shuffling rows", () => {
  const spawn = event(
    "spawn",
    "spawnAgent",
    ["a", "b"],
    ["Researcher", "Builder"],
    [
      ["a", "pendingInit"],
      ["b", "pendingInit"],
    ],
  );
  const started = event(
    "start-a",
    "started",
    ["a"],
    ["Researcher"],
    [["a", "running"]],
    "a",
  );
  const done = event(
    "wait-a",
    "wait",
    ["a"],
    ["Researcher"],
    [["a", "completed"]],
  );
  const stopped = event(
    "stop-b",
    "interrupted",
    ["b"],
    ["Builder"],
    [["b", "interrupted"]],
    "b",
  );
  const stages = [
    { items: [spawn], statuses: ["starting", "starting"] },
    {
      items: [spawn, started],
      statuses: ["working", "starting"],
    },
    {
      items: [spawn, started, done],
      statuses: ["done", "starting"],
    },
    {
      items: [spawn, started, done, stopped],
      statuses: ["done", "stopped"],
    },
  ];
  for (const stage of stages) {
    const result = summary(stage.items);
    expect(result.map((agent) => agent.label)).toEqual([
      "Researcher",
      "Builder",
    ]);
    expect(result.map((agent) => agent.status)).toEqual(stage.statuses);
  }
});

it("retains a failed child beside independently completed siblings", () => {
  const result = summary([
    event(
      "spawn",
      "spawnAgent",
      ["a", "b"],
      ["Researcher", "Builder"],
      [
        ["a", "running"],
        ["b", "running"],
      ],
    ),
    event(
      "wait",
      "wait",
      ["a", "b"],
      ["Researcher", "Builder"],
      [
        ["a", "completed"],
        ["b", "errored"],
      ],
    ),
  ]);
  expect(result.map((agent) => agent.status)).toEqual(["done", "failed"]);
});

it("counts paired spawn and native completion observations as one child", () => {
  const result = summary([
    event(
      "spawn",
      "spawnAgent",
      ["child-1"],
      ["Reviewer"],
      [["child-1", "completed"]],
    ),
    event("activity", "completed", [], [], [], "child-1"),
  ]);
  expect(result).toEqual([
    {
      id: "spawn:child-1",
      label: "Reviewer",
      status: "done",
      agentKey: "child-1",
    },
  ]);
});

it.each(["pendingInit", "running"])(
  "completes a %s child even when its selection target is unavailable",
  (state) => {
    const result = summary([
      event("spawn", "spawnAgent", ["a"], ["Reviewer"], [["a", state]]),
      event("native", "completed", [], [], [], "a"),
    ]);
    expect(result[0]).toMatchObject({ status: "done" });
    expect(result[0].target).toBeUndefined();
  },
);

it("does not infer a child from a started event without a retained spawn", () => {
  const started = event(
    "started",
    "started",
    ["a"],
    ["Researcher"],
    [["a", "running"]],
    "a",
  );
  const done = event(
    "wait",
    "wait",
    ["a"],
    ["Researcher"],
    [["a", "completed"]],
  );
  expect(summary([started])).toEqual([]);
  expect(summary([started, done]).map((agent) => agent.status)).toEqual([]);
});

it("keeps an unknown outcome apart from a stop", () => {
  const result = summary([
    event(
      "spawn",
      "spawnAgent",
      ["a", "b"],
      ["Lost", "Stopped"],
      [
        ["a", "unknown"],
        ["b", "interrupted"],
      ],
    ),
  ]);
  expect(result.map((agent) => agent.status)).toEqual(["unknown", "stopped"]);
});

it("keeps a resumed child working past an earlier wait that saw it complete", () => {
  const spawn = (state: string, currentAgents: string[]) => {
    const item = event(
      "spawn",
      "spawnAgent",
      ["a"],
      ["Reviewer"],
      [["a", state]],
    );
    return { ...item, payload: { ...item.payload, currentAgents } } as AcpItem;
  };
  const waited = event(
    "wait",
    "wait",
    ["a"],
    ["Reviewer"],
    [["a", "completed"]],
  );
  const native = event("native", "completed", [], [], [], "a");

  expect(summary([spawn("completed", []), waited])[0].status).toBe("done");
  expect(summary([spawn("running", ["a"]), waited])[0].status).toBe("working");
  expect(summary([spawn("running", ["a"]), waited, native])[0].status).toBe(
    "working",
  );
});

it("projects native Codex subAgentActivity started/completed items without a spawnAgent item", () => {
  const native = (id: string, operation: string, key: string, label: string) =>
    ({
      id,
      projectId: "project",
      chatId: "chat",
      sessionId: "session",
      kind: "collaboration",
      payload: {
        operation,
        label,
        agentKey: key,
        agentKeys: [],
        receiverLabels: [],
        agentStates: [],
      },
    }) as unknown as AcpItem;

  const started = [
    native("s-gpu", "started", "thread-gpu", "gpu"),
    native("s-cpu", "started", "thread-cpu", "cpu"),
    native("s-mem", "started", "thread-mem", "memory"),
  ];
  const live = summary(started);
  expect(live.map((a) => [a.label, a.status, Boolean(a.target)])).toEqual([
    ["gpu", "working", true],
    ["cpu", "working", true],
    ["memory", "working", true],
  ]);

  const settled = summary([
    ...started,
    native("d-cpu", "completed", "thread-cpu", "cpu"),
    native("d-mem", "interrupted", "thread-mem", "memory"),
  ]);
  expect(settled.map((a) => [a.label, a.status])).toEqual([
    ["gpu", "working"],
    ["cpu", "done"],
    ["memory", "stopped"],
  ]);

  const page = {
    projectId: "project",
    chatId: "chat",
    currentSessionId: null,
    turns: [{ id: "turn", sessionId: "session", items: started }],
  } as unknown as AcpChatPage;
  expect(invocationOf(page, "s-gpu", "thread-gpu")).toBe("s-gpu:thread-gpu");
  // A cold/closed chat with `currentSessionId: null` still projects its latest
  // session's subagents in Overview so users can inspect historical transcripts.
  expect(
    projectRecentAgents(page, "chat").map((a) => [a.label, Boolean(a.target)]),
  ).toEqual([
    ["gpu", true],
    ["cpu", true],
    ["memory", true],
  ]);
});
