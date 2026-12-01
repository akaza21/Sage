import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { win32 } from "node:path";

import type { AcpItem, SafeResourceLocation } from "../../../domain/acp";
import { PrimaryActivities } from "./PrimaryActivities";
import type { ComponentProps } from "react";
import type { ToolRollup } from "./toolActivityRollup";
import { terminalToolStates } from "./statusSemantics";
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
import { ChatTranscriptTurnSummary } from "../ChatTranscriptFooter";
import type { TurnProjection } from "../../../domain/acp";
import {
  groupPrimaryActivities,
  toolRollupLabel,
  toolRollupDurationLabel,
  toolRollupState,
} from "./toolActivityRollup";

afterEach(cleanup);

it.each([
  [
    '[path] -NoProfile -Command "Get-Content -LiteralPath README.md"',
    "Get-Content -LiteralPath README.md",
  ],
  [
    `"${win32.resolve("/Program Files/PowerShell/7/pwsh.exe").replaceAll("\\", "\\\\")}" -NoLogo -NonInteractive -Command "Add-Content README.md [redacted]"`,
    "Add-Content README.md [redacted]",
  ],
  [
    "/bin/bash -lc 'npm test -- --token [redacted]'",
    "npm test -- --token [redacted]",
  ],
  ["Get-Content README.md", "Get-Content README.md"],
])(
  "names the actual command, not its shell wrapper: %s",
  (command, expected) => {
    const item = tool("shell-label", "execute");
    if (item.payload.presentation.kind !== "execute")
      throw new Error("Expected command");
    item.payload.presentation.summary = command;
    item.payload.outputSummary = "PowerShell profile failed to load";
    const { container } = render(
      <ToolActivityRollup
        rollup={{ kind: "execute", commandActivity: "ordinary", items: [item] }}
        interactive
      />,
    );
    expect(container.querySelector("summary")).toHaveTextContent(
      `Ran ${expected}`,
    );
    expect(container.querySelector("summary")).not.toHaveTextContent(
      /NoProfile|NoLogo|NonInteractive|profile failed/,
    );
  },
);

type ToolItem = Extract<AcpItem, { kind: "toolCall" }>;

it("keeps redacted command labels stable across output-only item replacements and updates changed commands", () => {
  const item = tool("replacement", "execute");
  if (item.payload.presentation.kind !== "execute")
    throw new Error("Expected command");
  item.payload.presentation.summary =
    '[path] -NoProfile -Command "Get-Content [redacted]"';
  expect(toolRollupLabel("execute", [item])).toBe("Ran Get-Content [redacted]");
  const refreshed = {
    ...item,
    revision: "2" as never,
    payload: { ...item.payload, outputSummary: "new output" },
  };
  expect(toolRollupLabel("execute", [refreshed])).toBe(
    "Ran Get-Content [redacted]",
  );
  const changed = {
    ...refreshed,
    payload: {
      ...refreshed.payload,
      presentation: {
        ...item.payload.presentation,
        summary: '[path] -NoProfile -Command "npm test"',
      },
    },
  };
  expect(toolRollupLabel("execute", [changed])).toBe("Ran npm test");
});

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

const unavailableFile: SafeResourceLocation = {
  kind: "unavailable",
  reason: "foreign",
  label: "Outside the project",
};

describe("ToolActivityRollup", () => {
  it("opens Shell through both Worked disclosures and reopens Worked with the row closed", async () => {
    const command = tool("shell", "execute");
    command.payload.inputSummary = "npm run check";
    const turn: TurnProjection = {
      id: command.turnId,
      sessionId: command.sessionId,
      runtimeEpoch: command.runtimeEpoch,
      ordinal: 1,
      revision: command.revision,
      state: "completed",
      createdAt: 1,
      updatedAt: 1001,
      terminalAt: 1001,
      items: [command],
      activities: [],
      browserOperations: [],
      browserOperationsCollapsed: 0,
    };
    render(
      <ChatTranscriptTurnSummary turn={turn} hasActivities>
        <ToolActivityRollup
          rollup={{
            kind: "execute",
            commandActivity: "ordinary",
            items: [command],
          }}
          interactive={false}
        />
      </ChatTranscriptTurnSummary>,
    );
    const worked = screen.getByRole("button", { name: /^Worked for/ });
    expect(worked).toHaveAttribute("aria-expanded", "false");
    expect(document.querySelector(".acp-tool-rollup")).toBeNull();
    expect(screen.queryByLabelText("Command line")).toBeNull();
    fireEvent.click(worked);
    expect(worked).toHaveAttribute("aria-expanded", "true");
    let row = document.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
    expect(row.open).toBe(false);
    expect(row.querySelector(".acp-tool-rollup__chevron")).not.toBeNull();
    fireEvent.click(row.querySelector("summary")!);
    fireEvent(row, new Event("toggle"));
    expect(screen.queryByText("Shell")).toBeNull();
    expect(
      row.querySelector(".acp-tool-rollup__items .acp-tool-rollup"),
    ).toBeNull();
    expect(screen.getByLabelText("Command line").textContent).toBe(
      "$ npm run check",
    );
    fireEvent.click(worked);
    expect(screen.queryByLabelText("Command line")).toBeNull();
    fireEvent.click(worked);
    row = document.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
    expect(row.open).toBe(false);
    expect(screen.queryByLabelText("Command line")).toBeNull();
  });

  it("never double-nests a single command rollup and reveals Output behind its own toggle", () => {
    const running = tool("cmd-run", "execute");
    running.toolState = "inProgress";
    running.payload.inputSummary = "npm run check";
    running.payload.outputSummary = "compiling...\n";
    render(
      <ToolActivityRollup
        rollup={{
          kind: "execute",
          commandActivity: "ordinary",
          items: [running],
        }}
        interactive
      />,
    );
    const rollup =
      document.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
    expect(rollup.querySelector("summary")).toHaveTextContent(
      "Running npm run check",
    );
    rollup.open = true;
    fireEvent(rollup, new Event("toggle"));
    expect(
      rollup.querySelectorAll(".acp-tool-rollup__items .acp-tool-rollup"),
    ).toHaveLength(0);
    expect(screen.queryByText("Shell")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("In progress");
    expect(screen.getByLabelText("Command line").textContent).toBe(
      "$ npm run check",
    );
    const outputDisclosure =
      rollup.querySelector<HTMLDetailsElement>(".acp-cmd > details")!;
    expect(outputDisclosure.open).toBe(false);
    outputDisclosure.open = true;
    fireEvent(outputDisclosure, new Event("toggle"));
    expect(screen.getByLabelText("Command output")).toBeVisible();
  });

  it.each(["execute", "read", "edit", "search", "other"] as const)(
    "shows a live %s row as a shimmering label with no spinner, chip or duration",
    (kind) => {
      const item = {
        ...tool("live", kind),
        toolState: "inProgress" as const,
        terminalAt: null,
      };
      const rollup = {
        kind,
        commandActivity: "ordinary" as const,
        items: [item],
      };
      const { rerender } = render(
        <ToolActivityRollup rollup={rollup} interactive />,
      );
      const summary = document.querySelector(".acp-tool-rollup > summary")!;
      expect(summary.querySelector(".acp-live-shimmer")).not.toBeNull();
      expect(summary.querySelector(".acp-tool-running")).toBeNull();
      expect(summary.querySelector(".acp-state")).toBeNull();
      expect(summary.querySelector(".acp-tool-rollup__duration")).toBeNull();
      expect(summary.getAttribute("aria-label")).toMatch(/, In progress$/);
      for (const state of ["completed", "failed", "cancelled"] as const) {
        rerender(
          <ToolActivityRollup
            rollup={{
              ...rollup,
              items: [{ ...item, toolState: state, terminalAt: 1001 }],
            }}
            interactive
          />,
        );
        expect(summary.querySelector(".acp-live-shimmer")).toBeNull();
        expect(summary.getAttribute("aria-label")).toMatch(/, 1s$/);
      }
    },
  );

  it("leaves generic subagent tool wording unchanged without a binding-supplied Task lifecycle", () => {
    const generic = tool("generic", "subagent");
    generic.payload.presentation = {
      kind: "subagent",
      label: "Subagent activity",
      activityId: null,
    };
    const task = tool("task", "subagent");
    task.payload.presentation = {
      kind: "subagent",
      label: "Reviewer",
      activityId: null,
      taskLifecycle: true,
    } as ToolItem["payload"]["presentation"];
    expect(toolRollupLabel("subagent", [generic])).toBe("Subagent activity");
    expect(toolRollupLabel("subagent", [generic, generic])).toBe(
      "Ran 2 subagents",
    );
    expect(groupPrimaryActivities([task, generic])).toHaveLength(2);
  });
  it("summarizes all 64 admitted Task tools including a failure in the final slot", () => {
    const items = Array.from({ length: 65 }, (_, index) =>
      tool(`task-${index}`, "subagent"),
    );
    items[63].toolState = "failed";
    const groups = groupPrimaryActivities(items);
    expect(groups).toHaveLength(2);
    const first = groups[0];
    if (first.kind !== "toolRollup") throw new Error("Expected Task rollup");
    expect(first.rollup.items).toHaveLength(64);
    expect(toolRollupLabel("subagent", first.rollup.items)).toBe(
      "63 subagents finished · Subagent failed",
    );
  });
  it("uses supplied Task labels and each tool's state without claiming child reads", async () => {
    const completed = tool("task-a", "subagent");
    completed.payload.presentation.label = "Review accessibility";
    const working = tool("task-b", "subagent");
    working.payload.presentation.label = "Check build";
    working.toolState = "inProgress";
    working.terminalAt = null;
    render(
      <ToolActivityRollup
        interactive
        rollup={{
          kind: "subagent",
          commandActivity: "ordinary",
          items: [completed, working],
        }}
      />,
    );
    expect(
      screen.getByText(
        "Review accessibility finished · Check build started working",
      ),
    ).toBeVisible();
    expect(screen.queryByRole("button", { name: /Open Subagent/ })).toBeNull();
    expect(screen.queryByRole("tab", { name: /Subagent/ })).toBeNull();
    fireEvent.click(
      screen.getByText(
        "Review accessibility finished · Check build started working",
      ),
    );
    expect(await screen.findByText("Review accessibility")).toBeVisible();
    expect(screen.getByText("Check build")).toBeVisible();
  });

  it("names an observed pending Task as started and preserves approval and terminal outcomes", () => {
    for (const [state, wording] of [
      ["pending", "started working"],
      ["waitingForApproval", "waiting for approval"],
      ["declined", "declined"],
      ["cancelled", "stopped"],
      ["failed", "failed"],
    ] as const) {
      const task = tool("task", "subagent");
      task.payload.presentation.label = "Reviewer";
      task.toolState = state;
      expect(toolRollupLabel("subagent", [task])).toBe(`Reviewer ${wording}`);
    }
  });
  it("groups adjacent tools of one kind family in order and bounds a group", () => {
    const items = [
      tool("file-1", "read"),
      tool("search", "search"),
      tool("command", "execute"),
      tool("edit", "edit"),
      tool("delete", "delete"),
    ];
    const grouped = groupPrimaryActivities(items);

    expect(
      grouped.map((row) =>
        row.kind === "toolRollup"
          ? [row.rollup.kind, row.rollup.items.map((item) => item.id)]
          : null,
      ),
    ).toEqual([
      ["mixed", ["file-1", "search"]],
      ["execute", ["command"]],
      ["mixed", ["edit", "delete"]],
    ]);
    const bounded = groupPrimaryActivities(
      Array.from({ length: 65 }, (_, index) => tool(`file-${index}`, "read")),
    );
    expect(bounded).toHaveLength(2);
    expect(
      bounded[0].kind === "toolRollup" && bounded[0].rollup.items,
    ).toHaveLength(64);
    expect(bounded[1]).toMatchObject({
      kind: "toolRollup",
      rollup: { items: [{ id: "file-64" }] },
    });
  });

  it("gives singleton edit, command, and read activity compact disclosures", () => {
    for (const [kind, item] of [
      ["edit", tool("edit-one", "edit", [mainFile])],
      ["execute", tool("command-one", "execute")],
      ["read", tool("read-one", "read", [otherFile])],
    ] as const) {
      expect(groupPrimaryActivities([item])).toMatchObject([
        { kind: "toolRollup", rollup: { kind, items: [{ id: item.id }] } },
      ]);
    }
  });

  it("keeps a single MCP call in a collapsed row named for its tool", () => {
    const mcp = tool("mcp-one", "mcp");
    expect(groupPrimaryActivities([mcp])).toMatchObject([
      {
        kind: "toolRollup",
        rollup: { kind: "mcp", items: [{ id: "mcp-one" }] },
      },
    ]);
    render(
      <ToolActivityRollup
        rollup={{ kind: "mcp", commandActivity: "ordinary", items: [mcp] }}
        interactive
      />,
    );
    const row = document.querySelector<HTMLDetailsElement>(".acp-tool-rollup");
    expect(row).not.toHaveAttribute("open");
    expect(row?.querySelector("summary")).toHaveTextContent("tool");
    expect(row?.querySelector("summary")).not.toHaveTextContent("server");
    expect(screen.queryByRole("group", { name: "MCP activity" })).toBeNull();
  });

  it.each([
    ["edit", "Edited files", "Editing files"],
    ["delete", "Edited files", "Editing files"],
    ["move", "Edited files", "Editing files"],
    ["read", "Explored files", "Exploring files"],
    ["search", "Explored files", "Exploring files"],
    ["fetch", "Searched the web", "Searching the web"],
    ["webSearch", "Searched the web", "Searching the web"],
    ["execute", "Ran a command", "Running a command"],
    ["mcp", "tool", "tool"],
    ["other", "other activity", "other activity"],
  ] as const)(
    "labels a %s row from its reported tool kind",
    (kind, settled, live) => {
      const item = tool(`${kind}-1`, kind, [mainFile]);
      expect(toolRollupLabel(kind, [item])).toBe(settled);
      expect(
        toolRollupLabel(kind, [{ ...item, toolState: "inProgress" }]),
      ).toBe(live);
    },
  );

  it("opens a file row to one line per file, without leading icons", () => {
    render(
      <ToolActivityRollup
        rollup={{
          kind: "read",
          commandActivity: "ordinary",
          items: [
            tool("file-1", "read", [mainFile]),
            tool("file-2", "search", [unavailableFile]),
          ],
        }}
        interactive
      />,
    );
    const row = document.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
    expect(row.querySelector("summary")).toHaveTextContent("Explored files");
    expect(row.querySelectorAll("summary svg")).toHaveLength(1);
    row.open = true;
    fireEvent(row, new Event("toggle"));
    expect(
      [
        ...row.querySelectorAll(
          ".acp-tool-rollup__items .acp-tool-rollup__label",
        ),
      ].map((label) => label.textContent),
    ).toEqual(["Read main.ts", "Search activity"]);
  });

  it.each([
    [1, "Ran a command"],
    [2, "Ran commands"],
    [3, "Ran commands"],
  ])("counts %s ordinary commands", (count, expected) => {
    expect(
      toolRollupLabel(
        "execute",
        Array.from({ length: count }, (_, index) =>
          tool(`command-${index}`, "execute"),
        ),
      ),
    ).toBe(expected);
  });

  it.each([
    ["completed", "Ran commands", "Ran tests"],
    ["inProgress", "Running a command", "Running tests"],
    ["pending", "Running a command", "Running tests"],
    [
      "waitingForApproval",
      "Awaiting approval to run a command",
      "Awaiting approval to run tests",
    ],
    ["failed", "Ran commands", "Ran tests"],
    ["cancelled", "Ran commands", "Cancelled tests"],
    ["declined", "Ran commands", "Rejected tests"],
  ] as const)(
    "names %s commands live or settled, keeping the state in the row",
    (toolState, ordinary, declaredSingleton) => {
      const items = [
        { ...tool("command-1", "execute"), toolState },
        { ...tool("command-2", "execute"), toolState },
      ];
      const live = !ordinary.startsWith("Ran");
      expect(toolRollupLabel("execute", items)).toBe(ordinary);
      expect(toolRollupLabel("execute", items, "declaredTest")).toBe(
        live ? declaredSingleton : "Ran tests · 2 commands",
      );
      expect(toolRollupLabel("execute", items, "ordinary", true)).toBe(
        "Ran commands",
      );
      expect(toolRollupLabel("execute", [items[0]], "declaredTest")).toBe(
        declaredSingleton,
      );
    },
  );

  it("keeps empty activity and input-less unknown tools out of command groups", () => {
    expect(groupPrimaryActivities([])).toEqual([]);
    expect(groupPrimaryActivities([tool("other", "other")])).toMatchObject([
      { kind: "toolRollup", rollup: { kind: "other" } },
    ]);
  });

  it("keeps chronological command groups separate across prose and expands in order", () => {
    const prose = {
      ...tool("prose", "think"),
      kind: "text" as const,
      toolState: null,
      payload: { role: "assistant" as const, text: "Next step" },
    };
    const grouped = groupPrimaryActivities([
      tool("one", "execute"),
      tool("two", "execute"),
      prose,
      tool("three", "execute"),
    ]);
    expect(
      grouped.map((row) =>
        row.kind === "item"
          ? row.item.id
          : row.kind === "toolRollup"
            ? row.rollup.items.map((item) => item.id)
            : row.items.map((item) => item.id),
      ),
    ).toEqual([["one", "two"], "prose", ["three"]]);
    const first = grouped[0];
    if (first.kind !== "toolRollup")
      throw new Error("Expected a command rollup");
    render(<ToolActivityRollup rollup={first.rollup} interactive />);
    const row = document.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
    row.open = true;
    fireEvent(row, new Event("toggle"));
    expect(
      row.querySelectorAll(
        ".acp-tool-rollup__items > .acp-tool-rollup__row > .acp-tool-rollup",
      ),
    ).toHaveLength(0);
    expect(
      [...row.querySelectorAll("[data-acp-item-id]")].map((card) =>
        card.getAttribute("data-acp-item-id"),
      ),
    ).toEqual(["one", "two"]);
  });

  it("caps 65 command calls in groups of 64 and one", () => {
    const grouped = groupPrimaryActivities(
      Array.from({ length: 65 }, (_, index) =>
        tool(`command-${index}`, "execute"),
      ),
    );
    expect(grouped).toMatchObject([
      {
        kind: "toolRollup",
        rollup: {
          items: Array.from({ length: 64 }, (_, index) => ({
            id: `command-${index}`,
          })),
        },
      },
      { kind: "toolRollup", rollup: { items: [{ id: "command-64" }] } },
    ]);
    const first = grouped[0];
    if (first.kind !== "toolRollup")
      throw new Error("Expected a command rollup");
    expect(first.rollup.items).toHaveLength(64);
    expect(toolRollupLabel("execute", first.rollup.items)).toBe("Ran commands");
  });

  describe.each([
    ["ordinary", "Ran commands"],
    ["declaredTest", "Ran tests · 2 commands"],
  ] as const)("mixed-state %s commands", (commandActivity, settled) => {
    it.each([
      ["failed", "failed"],
      ["cancelled", "cancelled"],
      ["declined", "declined"],
      ["inProgress", "inProgress"],
      ["pending", "pending"],
      ["waitingForApproval", "waitingForApproval"],
    ] as const)(
      "names the live %s command and keeps the state in the row",
      (toolState, rowState) => {
        const verb =
          toolState === "waitingForApproval"
            ? "Awaiting approval to run"
            : "Running";
        const count =
          toolState === "inProgress" ||
          toolState === "pending" ||
          toolState === "waitingForApproval"
            ? commandActivity === "declaredTest"
              ? `${verb} tests`
              : `${verb} a command`
            : settled;
        const completed = tool("completed", "execute", [], commandActivity);
        const unsettled = {
          ...tool("unsettled", "execute", [], commandActivity),
          toolState,
        };
        const { rerender } = render(
          <ToolActivityRollup
            rollup={{
              kind: "execute",
              commandActivity,
              items: [completed, unsettled],
            }}
            interactive
          />,
        );
        expect(
          document.querySelector(".acp-tool-rollup__label")?.textContent,
        ).toBe(count);
        expect(document.querySelector(".acp-tool-rollup")).toHaveAttribute(
          "data-activity-state",
          rowState,
        );
        rerender(
          <ToolActivityRollup
            rollup={{
              kind: "execute",
              commandActivity,
              items: [unsettled, completed],
            }}
            interactive
          />,
        );
        expect(
          document.querySelector(".acp-tool-rollup__label")?.textContent,
        ).toBe(count);
        expect(document.querySelector(".acp-tool-rollup")).toHaveAttribute(
          "data-activity-state",
          rowState,
        );
      },
    );
  });

  it.each([
    ["inProgress", "Running"],
    ["completed", "Ran"],
    ["pending", "Running"],
    ["waitingForApproval", "Awaiting approval to run"],
    ["failed", "Ran"],
    ["cancelled", "Cancelled"],
    ["declined", "Rejected"],
  ] as const)(
    "shows native input in one collapsed %s row and the same expanded command",
    (toolState, action) => {
      const base = tool("native-command", "execute");
      const command: ToolItem = {
        ...base,
        toolState,
        lifecycle:
          toolState === "pending"
            ? "started"
            : toolState === "inProgress" || toolState === "waitingForApproval"
              ? "streaming"
              : toolState === "failed"
                ? "failed"
                : toolState === "completed"
                  ? "completed"
                  : "cancelled",
        terminalAt:
          toolState === "pending" ||
          toolState === "inProgress" ||
          toolState === "waitingForApproval"
            ? null
            : 1,
        payload: { ...base.payload, inputSummary: "npm run check" },
      };
      render(
        <ToolActivityRollup
          rollup={{
            kind: "execute",
            commandActivity: "ordinary",
            items: [command],
          }}
          interactive
        />,
      );
      const row =
        document.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
      const summary = row.querySelector("summary")!;
      expect(row).not.toHaveAttribute("open");
      expect(row).toHaveAttribute("data-activity-state", toolState);
      expect(
        summary.querySelector(".acp-tool-rollup__label"),
      ).toHaveTextContent(`${action} npm run check`);
      expect(Boolean(summary.querySelector(".acp-live-shimmer"))).toBe(
        terminalToolStates.has(toolState) === false,
      );
      expect(summary.querySelector(".acp-state")).toBeNull();
      expect(screen.queryByLabelText("Command line")).toBeNull();
      row.open = true;
      fireEvent(row, new Event("toggle"));
      expect(screen.getByLabelText("Command line")).toHaveTextContent(
        "npm run check",
      );
    },
  );

  it("refreshes a mounted collapsed row when its input arrives later", () => {
    const command = {
      ...tool("late-command", "execute"),
      toolState: "inProgress" as const,
    };
    const rollup = {
      kind: "execute" as const,
      commandActivity: "ordinary" as const,
      items: [command],
    };
    const { rerender } = render(
      <ToolActivityRollup rollup={rollup} interactive />,
    );
    const row = document.querySelector(".acp-tool-rollup");
    expect(row).toHaveTextContent("Running a command");
    command.payload.inputSummary = "npm run lint";
    rerender(<ToolActivityRollup rollup={rollup} interactive />);
    expect(document.querySelectorAll(".acp-tool-rollup")).toHaveLength(1);
    expect(document.querySelector(".acp-tool-rollup")).toBe(row);
    expect(row).toHaveTextContent("Running npm run lint");
    expect(row).not.toHaveAttribute("open");
  });

  it("ellipsizes only the collapsed heredoc and keeps its full retained input on expansion", () => {
    const base = tool("heredoc", "execute");
    const inputSummary = "cat <<'EOF'\n" + "x".repeat(1_000) + "\nEOF";
    const command = {
      ...base,
      toolState: "inProgress" as const,
      payload: { ...base.payload, inputSummary },
    };
    render(
      <ToolActivityRollup
        rollup={{
          kind: "execute",
          commandActivity: "ordinary",
          items: [command],
        }}
        interactive
      />,
    );
    const row = document.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
    const label = row.querySelector(".acp-tool-rollup__label")!;
    expect(label.textContent?.length).toBeLessThanOrEqual(520);
    expect(label.textContent).not.toContain("\n");
    expect(label.textContent).toMatch(/\u2026$/);
    row.open = true;
    fireEvent(row, new Event("toggle"));
    expect(screen.getByLabelText("Command line").textContent).toBe(
      `$ ${inputSummary}`,
    );
  });

  it("shows Codex-shaped input that equals its label inside expanded Shell detail", () => {
    const base = tool("codex-command", "execute");
    const command = {
      ...base,
      toolState: "inProgress" as const,
      payload: {
        inputSummary: "npm run check",
        presentation: { ...base.payload.presentation, label: "npm run check" },
      },
    };
    const { rerender } = render(
      <ToolActivityRollup
        rollup={{
          kind: "execute",
          commandActivity: "ordinary",
          items: [command],
        }}
        interactive
      />,
    );
    const row = document.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
    expect(row.querySelector("summary")).toHaveTextContent(
      "Running npm run check",
    );
    row.open = true;
    fireEvent(row, new Event("toggle"));
    expect(screen.getByRole("group", { name: "npm run check" })).toBeVisible();
    expect(screen.getByLabelText("Command line").textContent).toBe(
      "$ npm run check",
    );
    rerender(
      <ToolActivityRollup
        rollup={{
          kind: "execute",
          commandActivity: "ordinary",
          items: [{ ...command, toolState: "completed" }],
        }}
        interactive
      />,
    );
    expect(row.querySelector("summary")).toHaveTextContent("Ran npm run check");
    expect(screen.getByLabelText("Command line").textContent).toBe(
      "$ npm run check",
    );
  });

  it("preserves literal quoted spaces in a collapsed retained command", () => {
    const base = tool("quoted-command", "execute");
    const command = {
      ...base,
      toolState: "inProgress" as const,
      payload: { ...base.payload, inputSummary: "printf 'two  spaces'" },
    };
    render(
      <ToolActivityRollup
        rollup={{
          kind: "execute",
          commandActivity: "ordinary",
          items: [command],
        }}
        interactive
      />,
    );
    expect(document.querySelector(".acp-tool-rollup__label")?.textContent).toBe(
      "Running printf 'two  spaces'",
    );
  });

  it("shows one live command row with its command before expansion", () => {
    const command: ToolItem = {
      ...tool("live-command", "execute"),
      lifecycle: "streaming",
      toolState: "inProgress",
      terminalAt: null,
      payload: {
        presentation: {
          kind: "execute",
          label: "Run command",
          summary: "powershell -NoProfile -File build.ps1",
          cwd: null,
          exitCode: null,
          outputTail: null,
          outputTruncated: false,
          resources: [],
          activity: "ordinary",
        },
        inputSummary: null,
      },
    };
    render(
      <ToolActivityRollup
        rollup={{
          kind: "execute",
          commandActivity: "ordinary",
          items: [command],
        }}
        interactive
      />,
    );

    const row = document.querySelector<HTMLDetailsElement>(".acp-tool-rollup");
    const summary = row?.querySelector("summary");
    expect(row).not.toHaveAttribute("open");
    expect(summary).toHaveTextContent(
      "Running powershell -NoProfile -File build.ps1",
    );
    expect(summary?.querySelector(".acp-tool-running")).toBeNull();
    expect(summary?.querySelector(".acp-live-shimmer")).not.toBeNull();
    expect(summary?.querySelector(".acp-tool-rollup__working")).toBeNull();
    expect(screen.queryByText("In progress")).toBeNull();
    fireEvent.click(summary!);
    expect(row).toHaveAttribute("open");
  });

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
