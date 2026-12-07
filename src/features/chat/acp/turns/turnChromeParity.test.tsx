import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { readFile } from "node:fs/promises";
import type { AcpItem, ToolPresentation } from "../../../../domain/acp";
import { AcpChatPresentation } from "../AcpChatPresentation";
import { TurnActivityItem } from "../activity/TurnActivityItem";
import { page, textItem } from "../acpProjection.fixture";
import { parityTool } from "../activityParity.fixture";

import { ChatTranscriptTurnSummary } from "../../transcript/ChatTranscriptFooter";
import { ToolItem } from "../activity/ToolItem";
import { PrimaryActivities } from "../activity/PrimaryActivities";
import type { ComponentProps } from "react";
import type { ToolRollup } from "../activity/toolActivityRollup";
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

it("removes dead partial chrome and turns the always-visible row chevron when open", async () => {
  const css = await readFile("src/features/chat/acp/acp-chat.css", "utf8");
  const detailCss = await readFile(
    "src/features/chat/acp/activity/acp-activity-details.css",
    "utf8",
  );
  expect(css).not.toContain(".acp-message__partial");
  expect(detailCss).not.toMatch(
    /\.acp-tool-rollup__chevron\s*\{[^}]*opacity:\s*0/s,
  );
  expect(detailCss).toMatch(
    /\.acp-tool-rollup\[open\]\s*> summary\s+\.acp-tool-rollup__chevron/,
  );
  expect(detailCss).not.toMatch(
    /\.acp-tool-rollup__items\s*\{[^}]*(?:max-height:\s*220px|overflow:\s*auto)/s,
  );
  expect(detailCss).not.toMatch(
    /\.acp-tool-rollup\[open\]\s*> summary\s*\{[^}]*background\s*:/s,
  );
  const cardCss = await readFile(
    "src/features/chat/acp/activity/acp-activity-cards.css",
    "utf8",
  );
  expect(cardCss).not.toMatch(/highlight-focus-halo-shadow/);
  expect(cardCss).not.toMatch(/border-left(?:-color)?\s*:/);
  expect(cardCss).toMatch(
    /\.acp-activity\s*>\s*summary:focus:not\(:focus-visible\)/,
  );
});

it("shows no rows under a collapsed Worked and reveals its groups collapsed", async () => {
  // Collapsed Worked shows answer only; expanding Worked reveals groups closed.
  const projection = page("completed");
  projection.turns[0].items = [
    {
      ...textItem(),
      id: "intro" as AcpItem["id"],
      ordinal: 0,
      payload: { role: "assistant", text: "Intro prose" },
    },
    { ...parityTool("read"), ordinal: 1 },
    { ...textItem(), ordinal: 2 },
  ];
  const { container } = render(
    <AcpChatPresentation
      page={projection}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
    />,
  );
  const worked = screen.getByRole("button", { name: /^Worked for/ });
  expect(container.querySelector(".acp-tool-rollup")).toBeNull();
  expect(container.querySelector(".chat-transcript-work__groups")).toBeNull();
  expect(screen.queryByText("Intro prose")).toBeNull();
  fireEvent.click(worked);
  expect(worked).toHaveAttribute("aria-expanded", "true");
  const read = container.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
  expect(read).not.toHaveAttribute("open");
  expect(screen.queryByText("fixture output")).toBeNull();
  expect(await screen.findByText("Intro prose")).toBeVisible();
  expect(
    screen.getByText("Intro prose").compareDocumentPosition(read) &
      Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  expect(
    read.compareDocumentPosition(await screen.findByText("Normalized answer")) &
      Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  read.open = true;
  fireEvent(read, new Event("toggle"));
  const file = read.querySelector<HTMLDetailsElement>(
    ".acp-tool-rollup__items details",
  )!;
  expect(screen.queryByText("fixture output")).toBeNull();
  file.open = true;
  fireEvent(file, new Event("toggle"));
  expect(screen.getByText("fixture output")).toBeVisible();
  fireEvent.click(worked);
  expect(container.querySelector(".acp-tool-rollup")).toBeNull();
});

it.each<ToolPresentation>([
  {
    kind: "search",
    label: "Search files",
    querySummary: "needle",
    resources: [],
    matchCount: 1,
    truncated: false,
  },
  {
    kind: "fetch",
    label: "Fetch page",
    url: "https://example.com",
    summary: "Page fetched",
  },
  {
    kind: "mcp",
    label: "Inspect",
    serverLabel: "Fixture",
    toolLabel: "Inspect",
    argumentsSummary: null,
    resultSummary: "Inspected",
  },
])(
  "reveals the latest $kind rollup closed, with or without an earlier compact row",
  (presentation) => {
    for (const withRead of [false, true]) {
      const projection = page("completed");
      const latestTool = parityTool("read", 2);
      latestTool.payload.presentation = presentation;
      projection.turns[0].items = [
        ...(withRead ? [parityTool("read")] : []),
        latestTool,
        textItem(),
      ];
      const { container, unmount } = render(
        <AcpChatPresentation
          page={projection}
          hasEarlier={false}
          loadingEarlier={false}
          historyError={null}
          projectRoots={[]}
          retentionIncomplete={false}
        />,
      );
      fireEvent.click(screen.getByRole("button", { name: /^Worked for/ }));
      const rows = [
        ...container.querySelectorAll<HTMLDetailsElement>(".acp-tool-rollup"),
      ];
      const latest = rows.at(-1)!;
      expect(latest).not.toHaveAttribute("open");
      latest.open = true;
      fireEvent(latest, new Event("toggle"));
      // A search joins the earlier read under Explored files; fetch and
      // MCP calls keep their own row.
      const joined = withRead && presentation.kind === "search";
      expect(rows).toHaveLength(withRead && !joined ? 2 : 1);
      const fileRows = latest.querySelectorAll(
        ".acp-tool-rollup__items > .acp-tool-rollup__row > .acp-tool-rollup",
      );
      if (presentation.kind === "mcp")
        expect(
          latest.querySelector('[data-acp-item-id="tool-2"]'),
        ).toBeVisible();
      else expect(fileRows).toHaveLength(joined ? 2 : 1);
      unmount();
    }
  },
);

it("keeps no padded activity group for a closed browser-only Worked", () => {
  const projection = page("completed");
  projection.turns[0].items = [textItem()];
  projection.turns[0].browserOperationsCollapsed = 1;
  const { container } = render(
    <AcpChatPresentation
      page={projection}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
    />,
  );
  expect(container.querySelector(".chat-transcript-work__groups")).toBeNull();
});

it("keeps no leading icon and no spinner when a read group mixes running and failed calls", () => {
  const { container } = render(
    <ToolActivityRollup
      interactive
      rollup={{
        kind: "read",
        commandActivity: "ordinary",
        items: [
          parityTool("read", 1, "failed"),
          parityTool("read", 2, "inProgress"),
        ],
      }}
    />,
  );
  const lead = container.querySelector(".acp-tool-rollup__summary-copy")!;
  expect(lead.querySelectorAll("svg")).toHaveLength(0);
  expect(lead.querySelector(".acp-tool-running")).toBeNull();
  expect(lead.querySelector(".acp-live-shimmer")).not.toBeNull();
});

it("never auto-opens a completed turn for an unresolved retained permission", () => {
  const projection = page("completed");
  projection.turns[0].items = [
    {
      ...parityTool(),
      kind: "permissionRequest",
      toolState: "waitingForApproval",
      payload: { state: "received" },
    } as unknown as AcpItem,
  ];
  const { container } = render(
    <ChatTranscriptTurnSummary turn={projection.turns[0]} hasActivities>
      <p>Retained tool work</p>
    </ChatTranscriptTurnSummary>,
  );
  expect(screen.getByRole("button", { name: /^Worked for/ })).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  expect(container.querySelector(".chat-transcript-work__groups")).toBeNull();
});

it("hides a completed Ran row while Worked is closed and shows it closed once open", () => {
  const projection = page("completed");
  projection.turns[0].items = [parityTool(), textItem()];
  render(
    <AcpChatPresentation
      page={projection}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
    />,
  );
  const worked = screen.getByRole("button", { name: /^Worked for/ });
  expect(worked).toHaveAttribute("aria-expanded", "false");
  expect(screen.queryByText("Ran git status --short")).toBeNull();
  fireEvent.click(worked);
  const row = screen.getByText("Ran git status --short");
  expect(row).toBeVisible();
  const disclosure = row.closest("details")!;
  expect(disclosure).not.toHaveAttribute("open");
  expect(screen.queryByText("Shell")).toBeNull();
  disclosure.open = true;
  fireEvent(disclosure, new Event("toggle"));
  expect(screen.queryByText("Shell")).toBeNull();
  expect(screen.getByLabelText("Command line")).toHaveTextContent(
    "$ git status --short",
  );
  expect(screen.getByText("✓ Success")).toBeVisible();
});

it("adds no empty tool row group beside a closed Worked without tool calls", () => {
  const projection = page("completed");
  const prose = { ...textItem(), id: "item-prose" } as AcpItem;
  if (prose.kind === "text") prose.payload.text = "Checked the preview first.";
  projection.turns[0].items = [prose, textItem()];
  const { container } = render(
    <AcpChatPresentation
      page={projection}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
    />,
  );
  expect(screen.getByRole("button", { name: /^Worked for/ })).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  expect(container.querySelector(".chat-transcript-work__groups")).toBeNull();
});

it.each([
  ["cancelled", { kind: "cancelledByUser" }, "Cancelled by you"],
  ["interrupted", undefined, "Interrupted"],
] as const)(
  "places the %s notice after the stopped answer, never above the prompt",
  async (state, reason, label) => {
    const projection = page(state, reason);
    projection.turns[0].items = [
      {
        ...textItem(),
        id: "prompt" as AcpItem["id"],
        ordinal: 1,
        payload: { role: "user", text: "User prompt" },
      },
      { ...textItem(), ordinal: 2, lifecycle: "cancelled" },
    ];
    render(
      <AcpChatPresentation
        page={projection}
        hasEarlier={false}
        loadingEarlier={false}
        historyError={null}
        projectRoots={[]}
        retentionIncomplete={false}
      />,
    );
    const notice = screen.getByRole("status", { name: label });
    expect(screen.queryByText("Partial answer retained")).toBeNull();
    const answer = await screen.findByText("Normalized answer");
    expect(
      answer.compareDocumentPosition(notice) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      screen.getByText("User prompt").compareDocumentPosition(answer) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  },
);

it.each(["started", "completed", "failed", "cancelled"] as const)(
  "renders %s compaction as an icon-led activity row with its outcome",
  (lifecycle) => {
    const notice = {
      ...textItem(),
      kind: "compactionNotice",
      lifecycle,
      payload: {},
    } as AcpItem & { kind: "compactionNotice" };
    const { container } = render(<TurnActivityItem item={notice} />);
    const row = screen.getByRole("status");
    expect(row.firstElementChild?.tagName.toLowerCase()).toBe("svg");
    expect(row).toHaveAttribute("data-activity-state", lifecycle);
    expect(container.querySelector(".acp-compaction-notice")).toHaveClass(
      "acp-activity-row",
    );
  },
);

it("keeps a simple completed answer's Worked duration without an empty disclosure", () => {
  const projection = page("completed");
  projection.turns[0].createdAt = 1_000;
  projection.turns[0].terminalAt = 6_000;
  const { container } = render(
    <AcpChatPresentation
      page={projection}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
    />,
  );
  expect(screen.getByText("Worked for 5s")).toBeVisible();
  expect(container.querySelector(".chat-transcript-work__toggle")).toBeNull();
});

it.each(["completed"] as const)(
  "omits orphan retry-only actions for a %s tool-only turn",
  (state) => {
    const projection = page(state);
    projection.turns[0].items = [parityTool()];
    const { container } = render(
      <AcpChatPresentation
        page={projection}
        hasEarlier={false}
        loadingEarlier={false}
        historyError={null}
        projectRoots={[]}
        retentionIncomplete={false}
        onRetry={vi.fn()}
      />,
    );
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    expect(container.querySelector(".chat-transcript-actions")).toBeNull();
  },
);

it.each(["cancelled", "interrupted"] as const)(
  "keeps Retry with the %s notice before any prose",
  (state) => {
    const projection = page(state);
    projection.turns[0].items = [parityTool()];
    const retry = vi.fn();
    render(
      <AcpChatPresentation
        page={projection}
        hasEarlier={false}
        loadingEarlier={false}
        historyError={null}
        projectRoots={[]}
        retentionIncomplete={false}
        onRetry={retry}
      />,
    );
    const button = screen.getByRole("button", { name: "Retry" });
    expect(button.previousElementSibling?.className).toBe("acp-turn__header");
    fireEvent.click(button);
    expect(retry).toHaveBeenCalledOnce();
  },
);

it("opens no compact rollup when Worked is opened", () => {
  const projection = page("completed");
  projection.turns[0].items = [
    parityTool("read", 1),
    { ...textItem(), id: "middle" as AcpItem["id"], ordinal: 3 },
    { ...parityTool("execute", 2), ordinal: 4 },
    { ...textItem(), ordinal: 5 },
  ];
  const { container } = render(
    <AcpChatPresentation
      page={projection}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
    />,
  );
  const work = screen.getByRole("button", { name: /^Worked for/ });
  expect(work).toHaveAttribute("aria-expanded", "false");
  expect(container.querySelector(".acp-tool-command-frame")).toBeNull();
  fireEvent.click(work);
  const rows =
    container.querySelectorAll<HTMLDetailsElement>(".acp-tool-rollup");
  expect([...rows].map((row) => row.open)).toEqual([false, false]);
  rows[0].open = true;
  fireEvent(rows[0], new Event("toggle"));
  expect(rows[0].open).toBe(true);
});

it.each(["execute", "read", "edit"] as const)(
  "uses no leading icon, only the shimmer, for a running %s row",
  (kind) => {
    const projection = page("running");
    projection.turns[0].items = [parityTool(kind, 1, "inProgress")];
    const { container } = render(
      <AcpChatPresentation
        page={projection}
        hasEarlier={false}
        loadingEarlier={false}
        historyError={null}
        projectRoots={[]}
        retentionIncomplete={false}
      />,
    );
    const lead = container.querySelector(".acp-tool-rollup__summary-copy")!;
    expect(lead.querySelectorAll("svg")).toHaveLength(0);
    expect(lead.querySelector(".acp-tool-running")).toBeNull();
    expect(lead.querySelector(".acp-live-shimmer")).not.toBeNull();
  },
);

it.each(["completed", "failed"] as const)(
  "puts the %s tool outcome in the command step header with Output below",
  (state) => {
    const { container } = render(
      <ToolItem compact item={parityTool("execute", 1, state)} />,
    );
    const step = container.querySelector(".acp-cmd")!;
    expect(
      step.querySelector("header [aria-label='Command line']"),
    ).not.toBeNull();
    expect(step.querySelector("header [role='status']")).toHaveTextContent(
      state === "completed" ? "✓ Success" : "Failed",
    );
    expect(step.lastElementChild?.tagName).toBe("DETAILS");
    expect(step.lastElementChild?.querySelector("summary")).toHaveTextContent(
      "Output",
    );
  },
);

it("lists flat command step cards inside expanded Worked", () => {
  const projection = page("completed");
  projection.turns[0].items = [
    parityTool(),
    parityTool("execute", 2),
    textItem(),
  ];
  const { container } = render(
    <AcpChatPresentation
      page={projection}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: /^Worked for/ }));
  const group =
    container.querySelector<HTMLDetailsElement>(".acp-tool-rollup")!;
  expect(group.open).toBe(false);
  expect(container.querySelectorAll(".acp-cmd")).toHaveLength(0);
  group.open = true;
  fireEvent(group, new Event("toggle"));
  expect(
    container.querySelectorAll(
      ".acp-tool-rollup__items > .acp-tool-rollup__row > .acp-tool-rollup",
    ),
  ).toHaveLength(0);
  const steps = container.querySelectorAll(".acp-cmd");
  expect(steps).toHaveLength(2);
  const outputs =
    container.querySelectorAll<HTMLDetailsElement>(".acp-cmd > details");
  expect(outputs).toHaveLength(2);
  for (const output of outputs) expect(output.open).toBe(false);
});
