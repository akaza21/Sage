import { describe, expect, it } from "vitest";

import type { SessionStatus } from "../../domain/chat";
import type { AgentRailChat } from "../../domain/project";
import {
  chatRowTrailingState,
  compareAgentRailViewChats,
} from "./agentRailStatusView";

function chat(id: string, position: number, updatedAt?: number): AgentRailChat {
  return { id, title: id, pinned: false, position, updatedAt };
}

const trailing = (status: SessionStatus | undefined, unread: boolean) =>
  chatRowTrailingState(
    { id: "c1", status, finishedAt: undefined },
    status,
    false,
    {
      unread: unread ? new Set(["c1"]) : new Set(),
      attention: new Map(),
      railMeta: new Map(),
    },
    new Map(),
  );

describe("agent rail status view", () => {
  it("chooses one trailing state: attention, then activity, then unread", () => {
    expect(trailing("failed", true)).toEqual({
      kind: "failed",
      label: "Failed",
    });
    expect(trailing("waiting", true)).toEqual({
      kind: "waiting",
      label: "Waiting",
    });
    expect(trailing("working", true)).toEqual({
      kind: "working",
      label: "Working…",
    });
    expect(trailing("recovering", true)).toEqual({
      kind: "recovering",
      label: "Recovering",
    });
    expect(trailing("complete", true)).toEqual({
      kind: "unread",
      label: "Unread",
    });
    expect(trailing("idle", false)).toBeNull();
  });

  it("orders by last update, or by the person's own order", () => {
    const chats = [chat("old", 0, 10), chat("new", 2, 30), chat("mid", 1, 20)];
    const ids = (ordering: "recency" | "manual") =>
      chats
        .slice()
        .sort((left, right) => compareAgentRailViewChats(left, right, ordering))
        .map((entry) => entry.id);
    expect(ids("recency")).toEqual(["new", "mid", "old"]);
    expect(ids("manual")).toEqual(["old", "mid", "new"]);
  });
});
