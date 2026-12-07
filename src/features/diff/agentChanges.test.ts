import { expect, it } from "vitest";
import { snapshotPage } from "../../app/chat/agentDiff.fixture";
import type { ProjectRepositoryStatus } from "../../domain/repository";
import { projectChanges } from "./agentChanges";

const repositories: ProjectRepositoryStatus = {
  roots: [
    {
      rootId: "root-a",
      state: "repository",
      branch: "main",
      truncated: false,
      elapsedMs: 0,
      message: null,
      changes: [
        {
          resource: { rootId: "root-a", relativePath: "unstaged.ts" },
          indexStatus: "unchanged",
          worktreeStatus: "modified",
          additions: 2,
          deletions: 1,
        },
        {
          resource: { rootId: "root-a", relativePath: "staged.ts" },
          indexStatus: "added",
          worktreeStatus: "unchanged",
          additions: 3,
          deletions: 0,
        },
        {
          resource: { rootId: "root-a", relativePath: "both.ts" },
          indexStatus: "modified",
          worktreeStatus: "modified",
          additions: 5,
          deletions: 2,
        },
        {
          resource: { rootId: "root-a", relativePath: "src/shell.ts" },
          indexStatus: "unchanged",
          worktreeStatus: "modified",
          additions: 4,
          deletions: 2,
        },
      ],
    },
  ],
  truncated: false,
  elapsedMs: 0,
};

it("uses only the latest current-session turn for This turn", () => {
  const page = snapshotPage();
  const result = projectChanges("thisTurn", page, repositories);
  expect(result.entries).toHaveLength(1);
  expect(result.entries[0]).toMatchObject({
    source: "snapshot",
    statusBadge: "M",
  });
  const empty = {
    ...page.turns[0],
    id: "later" as never,
    ordinal: 2,
    items: [],
  };
  expect(
    projectChanges(
      "thisTurn",
      { ...page, turns: [...page.turns, empty] },
      repositories,
    ).entries,
  ).toEqual([]);
});

it("aggregates all turns in This chat so counts match TurnEditSummary 1-for-1", () => {
  const page = snapshotPage();
  const item = page.turns[0].items[0];
  if (item.kind !== "fileChangeDiff") throw new Error("Missing edit fixture");
  const secondTurn = {
    ...page.turns[0],
    id: "turn-2" as never,
    ordinal: 2,
    items: [
      {
        ...item,
        id: "item-2" as never,
        turnId: "turn-2" as never,
        payload: {
          ...item.payload,
          changes: [
            {
              ...item.payload.changes[0],
              operation: "created" as const,
              pairState: undefined,
              snapshotRevision: undefined,
              contentDigest: undefined,
              oldBytes: undefined,
              newBytes: undefined,
              resource: {
                kind: "resource" as const,
                resource: { rootId: "root-a", relativePath: "src/shell.ts" },
              },
            },
          ],
        },
      },
    ],
  };
  const multiTurn = { ...page, turns: [page.turns[0], secondTurn] };
  expect(
    projectChanges("thisTurn", multiTurn, repositories).entries,
  ).toHaveLength(1);
  const chatEntries = projectChanges(
    "thisChat",
    multiTurn,
    repositories,
  ).entries;
  expect(chatEntries.map((e) => e.resource.relativePath)).toEqual([
    "src/a.ts",
    "src/shell.ts",
  ]);
  expect(chatEntries[0]).toMatchObject({
    source: "snapshot",
    statusBadge: "M",
  });
  expect(chatEntries[1]).toMatchObject({
    source: "shellEdit",
    gitScope: "unstaged",
    statusBadge: "A",
  });
  expect(chatEntries[1].unavailable).toBeUndefined();
});

it("falls back to working-tree Git diff for shell-command edits without a diffRef", () => {
  const page = snapshotPage();
  const turn = { ...page.turns[0], items: [] };
  const workspaceChanges = [
    {
      turnId: turn.id,
      rootId: "root-a",
      relativePath: "src/shell.ts",
      operation: "updated" as const,
    },
  ];
  const result = projectChanges(
    "thisTurn",
    { ...page, turns: [turn] },
    repositories,
    workspaceChanges,
  );
  expect(result.entries).toEqual([
    expect.objectContaining({
      resource: { rootId: "root-a", relativePath: "src/shell.ts" },
      source: "shellEdit",
      gitScope: "unstaged",
      additions: 4,
      deletions: 2,
      statusBadge: "M",
    }),
  ]);
  expect(result.entries[0].unavailable).toBeUndefined();
});

it("retains deleted files in delete-only and mixed This turn summaries", () => {
  const page = snapshotPage();
  const item = page.turns[0].items[0];
  if (item.kind !== "fileChangeDiff") throw new Error("Missing edit fixture");
  const deleted = {
    ...item.payload.changes[0],
    pairState: undefined,
    snapshotRevision: undefined,
    contentDigest: undefined,
    oldBytes: undefined,
    newBytes: undefined,
    operation: "deleted" as const,
    additions: 0,
    deletions: 7,
    resource: {
      kind: "unavailable" as const,
      reason: "missing" as const,
      label: "src/deleted.ts",
      displayResource: { rootId: "root-a", relativePath: "src/deleted.ts" },
    },
  };
  const withChanges = (mixed: boolean) => ({
    ...page,
    turns: [
      {
        ...page.turns[0],
        items: [
          {
            ...item,
            payload: {
              ...item.payload,
              changes: mixed
                ? [
                    {
                      ...deleted,
                      operation: "updated" as const,
                      resource: {
                        kind: "resource" as const,
                        resource: {
                          rootId: "root-a",
                          relativePath: "src/kept.ts",
                        },
                      },
                    },
                    deleted,
                  ]
                : [deleted],
            },
          },
        ],
      },
    ],
  });
  expect(
    projectChanges("thisTurn", withChanges(false), repositories).entries,
  ).toEqual([
    expect.objectContaining({
      resource: deleted.resource.displayResource,
      additions: 0,
      deletions: 7,
      statusBadge: "D",
      unavailable: expect.stringMatching(/deleted/i),
    }),
  ]);
  expect(
    projectChanges("thisTurn", withChanges(true), repositories).entries,
  ).toHaveLength(2);
});

it("separates status scopes without mislabelling combined HEAD data", () => {
  const unstaged = projectChanges("unstaged", null, repositories).entries;
  expect(unstaged.map((entry) => entry.resource.relativePath)).toEqual([
    "unstaged.ts",
    "both.ts",
    "src/shell.ts",
  ]);
  expect(unstaged[0].unavailable).toBeUndefined();
  expect(unstaged[1].unavailable).toBeUndefined();
  expect(unstaged.map((entry) => entry.gitScope)).toEqual([
    "unstaged",
    "unstaged",
    "unstaged",
  ]);
  expect(unstaged[1].additions).toBeNull();
  const staged = projectChanges("staged", null, repositories).entries;
  expect(staged.map((entry) => entry.resource.relativePath)).toEqual([
    "staged.ts",
    "both.ts",
  ]);
  expect(staged[0].statusBadge).toBe("A");
});

it.each([false, true])(
  "keeps one canonical row for edit/delete transitions (recreated=%s)",
  (recreated) => {
    const page = snapshotPage();
    const item = page.turns[0].items[0];
    if (item.kind !== "fileChangeDiff") throw new Error("Missing edit fixture");
    const change = {
      ...item.payload.changes[0],
      pairState: undefined,
      snapshotRevision: undefined,
      contentDigest: undefined,
      oldBytes: undefined,
      newBytes: undefined,
    };
    const deleted = {
      ...change,
      operation: "deleted" as const,
      additions: 0,
      deletions: 7,
      resource: {
        kind: "unavailable" as const,
        reason: "missing" as const,
        label: "src/a.ts",
        displayResource: { rootId: "root-a", relativePath: "src/a.ts" },
      },
    };
    const first = recreated ? deleted : change;
    const latest = recreated
      ? { ...change, operation: "created" as const, additions: 3, deletions: 0 }
      : deleted;
    const turn = {
      ...page.turns[0],
      items: [
        { ...item, payload: { ...item.payload, changes: [first] } },
        {
          ...item,
          id: "later-item" as typeof item.id,
          ordinal: 2,
          payload: { ...item.payload, changes: [latest] },
        },
      ],
    };
    const result = projectChanges(
      "thisTurn",
      { ...page, turns: [turn] },
      repositories,
    );
    expect(result.entries).toHaveLength(1);
    expect(result.entries[0]).toMatchObject({
      resource: { rootId: "root-a", relativePath: "src/a.ts" },
      additions: recreated ? 3 : 0,
      deletions: recreated ? 0 : 7,
      statusBadge: recreated ? "A" : "D",
    });
  },
);
