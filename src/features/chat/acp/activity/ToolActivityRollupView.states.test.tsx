import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { AcpItem, SafeResourceLocation } from "../../../../domain/acp";
import { PrimaryActivities } from "./PrimaryActivities";
import type { ComponentProps } from "react";
import type { ToolRollup } from "./toolActivityRollup";
function ToolActivityRollup({
  rollup,
  ...props
}: Pick<
  ComponentProps<typeof PrimaryActivities>,
  "interactive" | "onOpenResource"
> & { rollup: ToolRollup }) {
  return (
    <PrimaryActivities
      {...props}
      items={rollup.items}
      renderItem={() => null}
    />
  );
}
import {
  groupPrimaryActivities,
  toolRollupDurationLabel,
  toolRollupLabel,
  toolRollupState,
} from "./toolActivityRollup";

type ToolItem = Extract<AcpItem, { kind: "toolCall" }>;

function tool(
  id: string,
  kind: ToolItem["payload"]["presentation"]["kind"],
  resources: readonly SafeResourceLocation[] = [],
  commandActivity: ToolRollup["commandActivity"] = "ordinary",
): ToolItem {
  const presentation =
    kind === "read" ||
    kind === "edit" ||
    kind === "delete" ||
    kind === "imageView"
      ? { kind, label: `${kind} activity`, resources }
      : kind === "move"
        ? {
            kind,
            label: "Move activity",
            resources,
            originalResources: [],
          }
        : kind === "execute"
          ? {
              kind,
              label: "Command activity",
              summary: null,
              cwd: null,
              exitCode: null,
              outputTail: null,
              outputTruncated: false,
              resources: [],
              activity: commandActivity,
            }
          : kind === "search"
            ? {
                kind,
                label: "Search activity",
                querySummary: "needle",
                resources: [],
                matchCount: null,
                truncated: false,
              }
            : kind === "mcp"
              ? {
                  kind,
                  label: "MCP activity",
                  serverLabel: "server",
                  toolLabel: "tool",
                  argumentsSummary: null,
                  resultSummary: null,
                }
              : kind === "subagent"
                ? {
                    kind,
                    label: "Subagent activity",
                    activityId: null,
                    taskLifecycle: true,
                  }
                : kind === "fetch"
                  ? { kind, label: "Web activity", url: null, summary: null }
                  : kind === "switchMode"
                    ? {
                        kind,
                        label: "Mode activity",
                        modeId: null,
                        modeLabel: null,
                      }
                    : kind === "think"
                      ? { kind, label: "Thinking", summary: null }
                      : {
                          kind,
                          label: `${kind} activity`,
                          rawKind: null,
                          summary: null,
                        };
  return {
    id,
    projectId: "project-1",
    chatId: "chat-1",
    sessionId: "session-1",
    turnId: "turn-1",
    runtimeEpoch: "1",
    ordinal: 1,
    origin: "primary",
    activityId: null,
    lifecycle: "completed",
    revision: "1",
    createdAt: 1,
    updatedAt: 1,
    terminalAt: 1,
    kind: "toolCall",
    toolState: "completed",
    payload: { presentation, inputSummary: null },
  } as ToolItem;
}

const mainFile: SafeResourceLocation = {
  kind: "resource",
  resource: { rootId: "root-a", relativePath: "src/main.ts" },
};

const otherFile: SafeResourceLocation = {
  kind: "resource",
  resource: { rootId: "root-a", relativePath: "src/other.ts" },
};

describe("ToolActivityRollup", () => {
  it("shows a live edit as one shimmering row without a status chip", () => {
    const edit: ToolItem = {
      ...tool("live-edit", "edit", [mainFile]),
      lifecycle: "streaming",
      toolState: "inProgress",
      terminalAt: null,
    };
    render(
      <ToolActivityRollup
        rollup={{ kind: "edit", commandActivity: "ordinary", items: [edit] }}
        interactive
      />,
    );

    const row = document.querySelector<HTMLDetailsElement>(".acp-tool-rollup");
    expect(row?.querySelector("summary")).toHaveTextContent("Editing files");
    expect(row?.querySelector(".acp-tool-rollup__label")).toHaveClass(
      "acp-live-shimmer",
    );
    expect(row?.querySelector("summary .acp-state")).toBeNull();
    expect(
      row?.querySelectorAll("summary .acp-tool-rollup__summary-copy svg"),
    ).toHaveLength(0);
  });

  it("splits a live search and a live command into their own rows", () => {
    const live = (item: ToolItem): ToolItem => ({
      ...item,
      lifecycle: "streaming",
      toolState: "inProgress",
      terminalAt: null,
    });
    const command = live(tool("live-command", "execute"));
    command.payload = { ...command.payload, inputSummary: "node build.js" };
    render(
      <ToolActivityRollup
        rollup={{
          kind: "mixed",
          commandActivity: "ordinary",
          items: [live(tool("live-search", "search")), command],
        }}
        interactive
      />,
    );
    expect(
      [...document.querySelectorAll(".acp-tool-rollup > summary")].map(
        (summary) => summary.textContent,
      ),
    ).toEqual(["Exploring files", "Running node build.js"]);
  });

  it.each([
    ["ordinary", "Running a command"],
    ["declaredTest", "Running tests"],
  ] as const)(
    "keeps live work visible alongside a failed %s command",
    (commandActivity, expected) => {
      const items = [
        {
          ...tool("failed", "execute"),
          toolState: "failed" as const,
          lifecycle: "failed" as const,
        },
        {
          ...tool("running-one", "execute"),
          toolState: "inProgress" as const,
          lifecycle: "streaming" as const,
          terminalAt: null,
        },
        {
          ...tool("running-two", "execute"),
          toolState: "inProgress" as const,
          lifecycle: "streaming" as const,
          terminalAt: null,
        },
      ];
      for (const item of items) {
        if (item.payload.presentation.kind === "execute")
          item.payload.presentation.activity = commandActivity;
      }
      const rollup = { kind: "execute" as const, commandActivity, items };
      const { rerender } = render(
        <ToolActivityRollup rollup={rollup} interactive />,
      );
      const row =
        document.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
      expect(row).toHaveAttribute("data-activity-state", "inProgress");
      expect(row.querySelector(".acp-tool-rollup__label")?.textContent).toBe(
        expected,
      );
      expect(row.querySelector(".acp-tool-rollup__label")).toHaveClass(
        "acp-live-shimmer",
      );
      expect(row.querySelector("summary .acp-state")).toBeNull();
      rerender(
        <ToolActivityRollup
          rollup={{ ...rollup, items: [...items].reverse() }}
          interactive
        />,
      );
      expect(row).toHaveAttribute("data-activity-state", "inProgress");
      expect(row.querySelector(".acp-tool-rollup__label")?.textContent).toBe(
        expected,
      );
      expect(row.querySelector(".acp-tool-rollup__label")).toHaveClass(
        "acp-live-shimmer",
      );
    },
  );

  describe.each(["pending", "waitingForApproval"] as const)(
    "non-command %s rollups",
    (toolState) => {
      it.each([
        "read",
        "edit",
        "delete",
        "move",
        "search",
        "fetch",
        "think",
        "switchMode",
        "mcp",
        "subagent",
        "other",
      ] as const)("preserves main's in-progress rendering for %s", (kind) => {
        const item = {
          ...tool("unsettled", kind),
          toolState,
          terminalAt: null,
        };
        render(
          <ToolActivityRollup
            rollup={{ kind, commandActivity: "ordinary", items: [item] }}
            interactive
          />,
        );
        const row = document.querySelector(".acp-tool-rollup")!;
        expect(row).toHaveAttribute("data-activity-state", "inProgress");
        expect(row.querySelector(".acp-tool-rollup__label")).toHaveClass(
          "acp-live-shimmer",
        );
        expect(row.querySelector("summary .acp-state")).toBeNull();
        expect(screen.queryByRole("status", { name: "Running" })).toBeNull();
        expect(
          row.querySelectorAll(".acp-tool-rollup__summary-copy svg"),
        ).toHaveLength(0);
      });
    },
  );

  it("preserves main's failure precedence for non-command rollups", () => {
    const items = [
      { ...tool("failed", "read"), toolState: "failed" as const },
      { ...tool("pending", "read"), toolState: "pending" as const },
    ];
    expect(toolRollupState(items)).toBe("failed");
  });

  it("rolls up a declared test singleton without a pass count", () => {
    const test = {
      ...tool("test", "execute"),
      payload: {
        presentation: {
          kind: "execute" as const,
          cwd: null,
          exitCode: null,
          outputTail: null,
          outputTruncated: false,
          label: "Command activity",
          summary: null,
          resources: [],
          activity: "declaredTest" as const,
        },
        inputSummary: null,
      },
    };

    const grouped = groupPrimaryActivities([test]);
    expect(grouped).toMatchObject([
      {
        kind: "toolRollup",
        rollup: { kind: "execute", commandActivity: "declaredTest" },
      },
    ]);
    expect(toolRollupLabel("execute", [test], "declaredTest")).toBe(
      "Ran tests",
    );
  });

  it("shows a failed declared-test rollup without a false success meaning", () => {
    const failed = {
      ...tool("failed-test", "execute"),
      toolState: "failed" as const,
      payload: {
        presentation: {
          kind: "execute" as const,
          cwd: null,
          exitCode: null,
          outputTail: null,
          outputTruncated: false,
          label: "Command activity",
          summary: null,
          resources: [],
          activity: "declaredTest" as const,
        },
        inputSummary: null,
      },
    };
    render(
      <ToolActivityRollup
        rollup={{
          kind: "execute",
          commandActivity: "declaredTest",
          items: [failed],
        }}
        interactive
      />,
    );

    expect(screen.getByText("Ran tests")).toBeVisible();
    expect(document.querySelector(".acp-tool-rollup")).toHaveAttribute(
      "data-activity-state",
      "failed",
    );
    expect(
      document.querySelector(".acp-tool-rollup > summary")?.ariaLabel,
    ).toBe("Ran tests, Failed, <1s");
    expect(screen.queryByText("Failed")).toBeNull();
  });

  it("keeps declared tests separate from ordinary command groups", () => {
    const ordinary = tool("ordinary", "execute");
    const declared = {
      ...tool("test", "execute"),
      payload: {
        presentation: {
          kind: "execute" as const,
          cwd: null,
          exitCode: null,
          outputTail: null,
          outputTruncated: false,
          label: "Command activity",
          summary: null,
          resources: [],
          activity: "declaredTest" as const,
        },
        inputSummary: null,
      },
    };
    const grouped = groupPrimaryActivities([ordinary, declared]);
    expect(grouped).toHaveLength(2);
    expect(grouped[0]).toMatchObject({
      kind: "toolRollup",
      rollup: { commandActivity: "ordinary", items: [{ id: "ordinary" }] },
    });
    expect(grouped[1]).toMatchObject({
      kind: "toolRollup",
      rollup: { commandActivity: "declaredTest", items: [{ id: "test" }] },
    });
  });

  it("reflects failed, declined, cancelled, or active members in the rollup state", () => {
    const failed = {
      ...tool("failed", "execute"),
      toolState: "failed" as const,
    };
    const active = {
      ...tool("active", "execute"),
      toolState: "inProgress" as const,
    };
    const declined = {
      ...tool("declined", "execute"),
      toolState: "declined" as const,
    };
    const cancelled = {
      ...tool("cancelled", "execute"),
      toolState: "cancelled" as const,
    };
    expect(toolRollupState([failed, tool("completed", "execute")])).toBe(
      "failed",
    );
    expect(toolRollupState([active, tool("completed", "execute")])).toBe(
      "inProgress",
    );
    expect(toolRollupState([declined, tool("completed", "execute")])).toBe(
      "declined",
    );
    expect(toolRollupState([cancelled, tool("completed", "execute")])).toBe(
      "cancelled",
    );
    expect(toolRollupState([failed, active])).toBe("inProgress");
    expect(toolRollupLabel("execute", [failed, active])).toBe(
      "Running a command",
    );
    for (const unsettled of [failed, active, declined, cancelled]) {
      const grouped = groupPrimaryActivities([
        unsettled,
        tool("completed", "execute"),
      ]);
      expect(grouped).toMatchObject([
        {
          kind: "toolRollup",
          rollup: {
            kind: "execute",
            items: [{ id: unsettled.id }, { id: "completed" }],
          },
        },
      ]);
    }

    const declared = {
      ...tool("declared", "execute"),
      payload: {
        presentation: {
          kind: "execute" as const,
          cwd: null,
          exitCode: null,
          outputTail: null,
          outputTruncated: false,
          label: "Command activity",
          summary: null,
          resources: [],
          activity: "declaredTest" as const,
        },
        inputSummary: null,
      },
    };
    expect(
      toolRollupState([{ ...declared, toolState: "failed" as const }]),
    ).toBe("failed");
    expect(
      toolRollupState([{ ...declared, toolState: "declined" as const }]),
    ).toBe("declined");
    expect(
      toolRollupState([{ ...declared, toolState: "cancelled" as const }]),
    ).toBe("cancelled");
  });

  it("keeps command details inside the expanded activity row", () => {
    const first = {
      ...tool("command-1", "execute"),
      payload: {
        presentation: {
          kind: "execute" as const,
          cwd: null,
          exitCode: null,
          outputTail: null,
          outputTruncated: false,
          label: "Command activity",
          summary: "npm run build",
          resources: [],
          activity: "ordinary" as const,
        },
        inputSummary: null,
      },
    };
    render(
      <ToolActivityRollup
        rollup={{
          kind: "execute",
          commandActivity: "ordinary",
          items: [first, tool("command-2", "execute")],
        }}
        interactive
      />,
    );

    const disclosure =
      document.querySelector<HTMLDetailsElement>(".acp-tool-rollup");
    expect(disclosure).not.toHaveAttribute("open");
    expect(screen.getByText("Ran commands")).toBeVisible();
    expect(screen.queryByText("npm run build")).toBeNull();
    if (!disclosure) throw new Error("Expected the tool rollup disclosure");

    disclosure.open = true;
    fireEvent(disclosure, new Event("toggle"));

    expect(
      document.querySelector(
        ".acp-tool-rollup__items > .acp-tool-rollup__row > .acp-tool-rollup",
      ),
    ).toBeNull();
    expect(screen.getByLabelText("Command line").textContent).toBe(
      "$ npm run build",
    );
  });

  it("uses concise activity labels without kind icons", () => {
    const { rerender } = render(
      <ToolActivityRollup
        rollup={{
          kind: "edit",
          commandActivity: "ordinary",
          items: [tool("file-1", "edit", [mainFile])],
        }}
        interactive
      />,
    );

    expect(screen.getByText("Edited files")).toBeVisible();
    expect(
      document.querySelector("summary svg:not(.acp-tool-rollup__chevron)"),
    ).toBeNull();

    rerender(
      <ToolActivityRollup
        rollup={{
          kind: "execute",
          commandActivity: "ordinary",
          items: [tool("command-1", "execute")],
        }}
        interactive
      />,
    );

    expect(screen.getByText("Ran a command")).toBeVisible();
    expect(
      document.querySelector("summary svg:not(.acp-tool-rollup__chevron)"),
    ).toBeNull();
  });

  it("keeps a generic write projection out of the edited-file rollup", () => {
    const genericWrite = tool("write-generic", "other");
    expect(toolRollupLabel("other", [genericWrite])).toBe("other activity");
    expect(toolRollupLabel("other", [genericWrite, genericWrite])).toBe(
      "Used tools",
    );
  });

  it("names a schema-defined context compaction as one muted activity row", () => {
    const compaction = {
      ...tool("compaction-1", "other"),
      payload: {
        presentation: {
          kind: "other" as const,
          rawKind: null,
          label: "Context automatically compacted",
          summary: null,
        },
        inputSummary: null,
      },
    };
    expect(toolRollupLabel("other", [compaction])).toBe(
      "Context automatically compacted",
    );
    expect(groupPrimaryActivities([compaction])).toMatchObject([
      { kind: "toolRollup", rollup: { items: [{ id: "compaction-1" }] } },
    ]);
  });

  it("reports a rollup total duration instead of a wall-clock time", () => {
    const first = {
      ...tool("command-1", "execute"),
      createdAt: 1_000,
      terminalAt: 3_000,
    };
    const second = {
      ...tool("command-2", "execute"),
      createdAt: 3_000,
      terminalAt: 9_500,
    };

    expect(toolRollupDurationLabel([first, second])).toBe("9s");
    expect(
      toolRollupDurationLabel([first, { ...second, terminalAt: null }]),
    ).toBeNull();
    expect(toolRollupDurationLabel([])).toBeNull();

    render(
      <ToolActivityRollup
        rollup={{
          kind: "execute",
          commandActivity: "ordinary",
          items: [first, second],
        }}
        interactive
      />,
    );

    const summary = document.querySelector(".acp-tool-rollup > summary");
    expect(summary?.querySelector("time")).toBeNull();
    expect(summary).not.toHaveTextContent("9s");
    expect(summary).toHaveAttribute(
      "aria-label",
      "Ran commands, Completed, 9s",
    );
  });

  it("expands a group into one nested row per tool, each opening its card", () => {
    const first = tool("file-1", "read", [mainFile]);
    const second = tool("file-2", "read", [otherFile]);
    render(
      <ToolActivityRollup
        rollup={{
          kind: "read",
          commandActivity: "ordinary",
          items: [first, second],
        }}
        interactive
      />,
    );

    const disclosure =
      document.querySelector<HTMLDetailsElement>(".acp-tool-rollup");
    expect(disclosure).not.toBeNull();
    expect(disclosure).not.toHaveAttribute("open");
    expect(screen.queryByRole("group", { name: "read activity" })).toBeNull();
    if (!disclosure) throw new Error("Expected the tool rollup disclosure");

    disclosure.open = true;
    fireEvent(disclosure, new Event("toggle"));

    expect(disclosure.open).toBe(true);
    expect(disclosure).toHaveAttribute("open");
    const rows = disclosure.querySelectorAll<HTMLDetailsElement>(
      ".acp-tool-rollup__items > .acp-tool-rollup__row > .acp-tool-rollup",
    );
    expect(
      [...rows].map(
        (row) => row.querySelector(".acp-tool-rollup__label")?.textContent,
      ),
    ).toEqual(["Read main.ts", "Read other.ts"]);
    for (const row of rows) {
      row.open = true;
      fireEvent(row, new Event("toggle"));
    }
    expect(
      screen.getAllByRole("group", { name: "read activity" }),
    ).toHaveLength(2);
    expect(
      [...disclosure.querySelectorAll("[data-acp-item-id]")].map((card) =>
        card.getAttribute("data-acp-item-id"),
      ),
    ).toEqual(["file-1", "file-2"]);
    expect(disclosure.querySelector("summary .acp-state")).toBeNull();
  });

  it.each([
    [["read", "read"], "Explored files"],
    [["edit", "delete"], "Edited files"],
    [["execute", "execute"], "Ran commands"],
    [["mcp", "mcp"], "Used OpenAI Developer Docs integration"],
    [["imageView"], "Viewed an image"],
    [["imageView", "imageView"], "Viewed images"],
    [["webSearch"], "Searched the web"],
    [["search", "read"], "Explored files"],
    [["other", "other"], "Used tools"],
  ] as const)("words a finished %j group as %s", (kinds, expected) => {
    const items = kinds.map((kind, index) => {
      const item = tool(
        `tool-${index}`,
        kind === "imageView" ? "read" : "other",
      );
      item.payload.presentation =
        kind === "mcp"
          ? {
              kind,
              label: "search",
              serverLabel: "OpenAI Developer Docs",
              toolLabel: "Search OpenAI Docs",
              argumentsSummary: null,
              resultSummary: null,
            }
          : kind === "imageView"
            ? { kind, label: "Viewed an image", resources: [] }
            : kind === "webSearch"
              ? { kind, label: "Web search" }
              : tool("x", kind).payload.presentation;
      return item;
    });
    const label = toolRollupLabel(
      items.length === 1 ? items[0].payload.presentation.kind : "mixed",
      items,
    );
    expect(label).toBe(expected);
    expect(label).not.toMatch(/activity ·/);
  });

  it("names a live group by its kind family, or by its running command", () => {
    const read = tool("read", "read", [mainFile]);
    const live = {
      ...tool("live", "execute"),
      toolState: "inProgress" as const,
      terminalAt: null,
    };
    live.payload.inputSummary = "node build.js";
    expect(toolRollupLabel("execute", [tool("done", "execute"), live])).toBe(
      "Running node build.js",
    );
    expect(
      toolRollupLabel("read", [
        read,
        { ...tool("read-2", "read", [mainFile]), toolState: "inProgress" },
      ]),
    ).toBe("Exploring files");
    const mcp = tool("mcp", "mcp");
    expect(
      toolRollupLabel("mcp", [mcp, { ...mcp, toolState: "inProgress" }]),
    ).toBe("tool");
  });
});

it.each([
  ["execute", "failed", 1, "Ran npm test", "· Exited with code 1"],
  ["execute", "failed", null, "Ran npm test", "· Failed"],
  ["execute", "declined", null, "Rejected npm test", null],
  ["execute", "cancelled", null, "Cancelled npm test", null],
  ["execute", "completed", 0, "Ran npm test", null],
  ["read", "failed", null, "Explored files", "· Failed"],
  ["read", "declined", null, "Explored files", "· Rejected"],
] as const)(
  "names a settled %s %s call (exit %s) as %s with a grey outcome %s",
  (kind, toolState, exitCode, label, outcome) => {
    const base = tool(`outcome-${kind}-${toolState}`, kind);
    const presentation = base.payload.presentation;
    if (presentation.kind === "execute") presentation.exitCode = exitCode;
    const item: ToolItem = {
      ...base,
      toolState,
      terminalAt: 1,
      payload: { ...base.payload, inputSummary: "npm test" },
    };
    render(
      <ToolActivityRollup
        rollup={{ kind, commandActivity: "ordinary", items: [item] }}
        interactive
      />,
    );
    const summary = document.querySelector(".acp-tool-rollup > summary")!;
    expect(summary.querySelector(".acp-tool-rollup__label")).toHaveTextContent(
      label,
    );
    expect(
      summary.querySelector(".acp-tool-rollup__outcome")?.textContent ?? null,
    ).toBe(outcome);
  },
);

describe("compact search, media, fetch, switchMode, think and other rollups", () => {
  it("expands Explored files -> Search without duplicating the title, badges, or Tool output sub-card", () => {
    const searchItem: ToolItem = {
      ...tool("search-image-binary", "search"),
      payload: {
        presentation: {
          kind: "search",
          label: "Search image|binary",
          querySummary: "Search image|binary",
          resources: [],
          matchCount: null,
          truncated: false,
        },
        inputSummary: null,
        outputSummary: "No matches found",
      },
    };
    const { container } = render(
      <ToolActivityRollup
        rollup={{
          kind: "search",
          commandActivity: "ordinary",
          items: [searchItem],
        }}
        interactive
      />,
    );

    const outer =
      container.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
    expect(outer.querySelector("summary")).toHaveTextContent("Explored files");
    outer.open = true;
    fireEvent(outer, new Event("toggle"));

    const inner = outer.querySelector<HTMLDetailsElement>(
      ".acp-tool-rollup__items > .acp-tool-rollup__row > .acp-tool-rollup",
    )!;
    expect(inner.querySelector("summary")).toHaveTextContent(
      "Search image|binary",
    );
    inner.open = true;
    fireEvent(inner, new Event("toggle"));

    expect(screen.getAllByText("Search image|binary")).toHaveLength(1);
    expect(inner.querySelector(".acp-tool-card")).toBeNull();
    expect(inner.querySelector(".acp-tool-card__header")).toBeNull();
    expect(inner.querySelector(".acp-tool-card__duration")).toBeNull();
    expect(inner.querySelector(".acp-state")).toBeNull();
    expect(inner.querySelector(".acp-tool-output")).toBeNull();
    expect(screen.queryByText("Tool output")).toBeNull();
    expect(screen.queryByText("Completed")).toBeNull();
    expect(inner.querySelector(".acp-tool-compact > p")).toHaveTextContent(
      "No matches found",
    );
  });

  it("suppresses embedded query suffixes and shows inline file chips on compact search rows", () => {
    const onOpen = () => {};
    const searchItem: ToolItem = {
      ...tool("search-files", "search", [mainFile, otherFile]),
      payload: {
        presentation: {
          kind: "search",
          label: "Search image|binary",
          querySummary: "image|binary",
          resources: [mainFile, otherFile],
          matchCount: 2,
          truncated: false,
        },
        inputSummary: null,
        outputSummary: "Found 2 files",
      },
    };
    const { container } = render(
      <ToolActivityRollup
        rollup={{
          kind: "search",
          commandActivity: "ordinary",
          items: [searchItem],
        }}
        interactive
        onOpenResource={onOpen}
      />,
    );

    const outer =
      container.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
    outer.open = true;
    fireEvent(outer, new Event("toggle"));
    const inner = outer.querySelector<HTMLDetailsElement>(
      ".acp-tool-rollup__items > .acp-tool-rollup__row > .acp-tool-rollup",
    )!;
    inner.open = true;
    fireEvent(inner, new Event("toggle"));

    expect(screen.getAllByText("Search image|binary")).toHaveLength(1);
    expect(screen.queryByText("image|binary")).toBeNull();
    expect(
      screen.getByRole("button", { name: "Open file src/main.ts" }),
    ).toBeVisible();
    expect(
      screen.getByRole("button", { name: "Open file src/other.ts" }),
    ).toBeVisible();
    expect(inner.querySelector(".acp-tool-compact > p")).toHaveTextContent(
      "Found 2 files",
    );
  });

  it.each([
    [
      "imageView",
      {
        kind: "imageView",
        label: "View diagram.png",
        resources: [mainFile],
      },
      "main.ts",
    ],
    [
      "fetch",
      {
        kind: "fetch",
        label: "Fetch docs",
        url: "https://example.test/docs",
        summary: "200 OK",
      },
      "200 OK",
    ],
    [
      "switchMode",
      {
        kind: "switchMode",
        label: "Switch mode",
        modeId: "plan",
        modeLabel: "Plan mode",
      },
      "Plan mode",
    ],
    [
      "think",
      {
        kind: "think",
        label: "Think",
        summary: "Comparing layouts",
      },
      "Comparing layouts",
    ],
    [
      "other",
      {
        kind: "other",
        label: "Inspect cache",
        rawKind: "cache_inspect",
        summary: "Warm cache ready",
      },
      "Warm cache ready",
    ],
  ] as const)(
    "renders %s inside a rollup as a compact row without header/duration/Tool output chrome",
    (kind, presentation, expectedText) => {
      const item: ToolItem = {
        ...tool(`compact-${kind}`, kind),
        payload: { presentation, inputSummary: null, outputSummary: null },
      };
      const { container } = render(
        <ToolActivityRollup
          rollup={{ kind, commandActivity: "ordinary", items: [item] }}
          interactive
        />,
      );

      const outer =
        container.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
      outer.open = true;
      fireEvent(outer, new Event("toggle"));
      const nested = outer.querySelector<HTMLDetailsElement>(
        ".acp-tool-rollup__items > .acp-tool-rollup__row > .acp-tool-rollup",
      );
      if (nested) {
        nested.open = true;
        fireEvent(nested, new Event("toggle"));
      }

      expect(outer.querySelector(".acp-tool-compact")).not.toBeNull();
      expect(outer.querySelector(".acp-tool-card")).toBeNull();
      expect(outer.querySelector(".acp-tool-card__header")).toBeNull();
      expect(outer.querySelector(".acp-tool-card__duration")).toBeNull();
      expect(outer.querySelector(".acp-tool-output")).toBeNull();
      expect(screen.getByText(expectedText)).toBeVisible();
    },
  );

  it.each([
    "search",
    "imageView",
    "fetch",
    "switchMode",
    "think",
    "other",
  ] as const)("preserves failure output alert on compact %s rows", (kind) => {
    const base = tool(`fail-${kind}`, kind, [mainFile]);
    const item: ToolItem = {
      ...base,
      toolState: "failed",
      lifecycle: "failed",
      payload: {
        ...base.payload,
        outputSummary: `${kind} execution failed`,
      },
    };
    const { container } = render(
      <ToolActivityRollup
        rollup={{ kind, commandActivity: "ordinary", items: [item] }}
        interactive
      />,
    );

    const outer =
      container.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
    outer.open = true;
    fireEvent(outer, new Event("toggle"));
    const nested = outer.querySelector<HTMLDetailsElement>(
      ".acp-tool-rollup__items > .acp-tool-rollup__row > .acp-tool-rollup",
    );
    if (nested) {
      nested.open = true;
      fireEvent(nested, new Event("toggle"));
    }

    const alert = screen.getByRole("alert");
    expect(alert).toHaveClass("acp-tool-error");
    expect(alert).toHaveTextContent(`${kind} execution failed`);
  });
});
