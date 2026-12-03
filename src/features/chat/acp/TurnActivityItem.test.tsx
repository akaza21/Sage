import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { AcpChatPage, AcpItem } from "../../../domain/acp";
import { AcpChatPresentation } from "./AcpChatPresentation";
import { TurnActivityItem } from "./TurnActivityItem";
import { page as chatPage } from "./acpProjection.fixture";

afterEach(() => {
  cleanup();
});

function item<T extends AcpItem["kind"]>(
  kind: T,
  payload: Extract<AcpItem, { kind: T }>["payload"],
): Extract<AcpItem, { kind: T }> {
  return {
    id: `item-${kind}`,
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
    updatedAt: 2,
    terminalAt: 2,
    kind,
    toolState: null,
    payload,
  } as Extract<AcpItem, { kind: T }>;
}

it("renders context compaction as a compact shared notice", () => {
  const { container } = render(
    <TurnActivityItem item={item("compactionNotice", {})} />,
  );
  expect(screen.getByText("Context automatically compacted")).toBeVisible();
  expect(
    container.querySelector('[data-activity-kind="compactionNotice"]'),
  ).not.toBeNull();
  expect(screen.queryByRole("button", { name: /tool/i })).toBeNull();
});

it.each([
  ["started", "Compacting context…"],
  ["streaming", "Compacting context…"],
  ["completed", "Context automatically compacted"],
  ["failed", "Context compaction failed"],
  ["cancelled", "Context compaction cancelled"],
] as const)("renders shared %s compaction copy", (lifecycle, copy) => {
  render(
    <TurnActivityItem item={{ ...item("compactionNotice", {}), lifecycle }} />,
  );
  expect(screen.getByRole("status").textContent).toBe(copy);
});

it("does not invent compaction outcome copy for an unsupported lifecycle", () => {
  const { container } = render(
    <TurnActivityItem
      item={{ ...item("compactionNotice", {}), lifecycle: "unsupported" }}
    />,
  );
  expect(screen.queryByRole("status")).toBeNull();
  expect(
    container.querySelector('[data-activity-kind="compactionNotice"]'),
  ).toBeNull();
});

describe("TurnActivityItem", () => {
  it.each([
    ["browserMcpUnavailable", "Browser tools unavailable"],
    ["clientFileWriteRefused", "File write unavailable"],
    ["pi_retry", "Agent notice"],
    ["futureUnknownNotice42", "Agent notice"],
  ])(
    "gives notice %s a human heading without losing its message",
    (code, heading) => {
      render(
        <TurnActivityItem
          item={item("error", {
            code,
            message: "You can continue chatting.",
            recoverable: false,
          })}
        />,
      );
      const notice = screen.getByRole("alert");
      expect(within(notice).getByText(heading)).toBeVisible();
      expect(notice).toHaveTextContent("You can continue chatting.");
      expect(notice).not.toHaveTextContent(code);
    },
  );

  it("shows a live Thinking shimmer without rendering reasoning text", () => {
    const thought = item("thoughtSummary", { summary: "" });
    thought.lifecycle = "streaming";
    thought.terminalAt = null;
    const { container, rerender } = render(<TurnActivityItem item={thought} />);
    expect(screen.getByText("Thinking")).toBeVisible();
    expect(container.querySelector("details")).toBeNull();

    rerender(
      <TurnActivityItem
        item={{
          ...thought,
          payload: { summary: `Earlier line\n**${"x".repeat(300)}**\n\n` },
        }}
      />,
    );
    expect(screen.getByText("Thinking")).toHaveClass("acp-live-shimmer");
    expect(screen.queryByText("x".repeat(256))).toBeNull();
    expect(screen.queryByText("Earlier line")).toBeNull();
    expect(container.querySelector(".acp-markdown")).toBeNull();
    expect(
      container.querySelectorAll('[data-activity-kind="thought"]'),
    ).toHaveLength(1);

    rerender(
      <TurnActivityItem
        item={{
          ...thought,
          payload: {
            summary: "Earlier line\n**Review** `src/main.ts` and *tests*\n\n",
          },
        }}
      />,
    );
    expect(screen.getByText("Thinking")).toBeVisible();
    expect(screen.queryByText("Review src/main.ts and tests")).toBeNull();
    expect(screen.queryByText("x".repeat(256))).toBeNull();
  });

  it.each([
    ["### **Plan**", "Plan"],
    ["- *item*", "item"],
    ["1. `step`", "step"],
    ["2) next step", "next step"],
    ["> quote", "quote"],
    ["### Plan\n```ts\n\n", "Plan"],
    ["```ts\nconst value = 1;\n```", "const value = 1;"],
    ["```ts\n```\n\n", "Thinking"],
  ])("keeps the live thinking label stable for %j", (summary) => {
    const thought = item("thoughtSummary", { summary });
    thought.lifecycle = "streaming";
    thought.terminalAt = null;
    render(<TurnActivityItem item={thought} />);
    expect(screen.getByText("Thinking")).toHaveClass(
      "acp-thought",
      "acp-live-shimmer",
    );
  });

  it.each(["completed", "failed", "cancelled", "unsupported"] as const)(
    "settles thinking into a Thought for row when the item is %s",
    (lifecycle) => {
      const thought = item("thoughtSummary", {
        summary: "Checking the files.",
      });
      thought.lifecycle = "streaming";
      const { container, rerender } = render(
        <TurnActivityItem item={thought} />,
      );
      expect(screen.getByText("Thinking")).toBeVisible();
      rerender(<TurnActivityItem item={{ ...thought, lifecycle }} />);
      expect(screen.queryByText("Thinking")).toBeNull();
      expect(container).toHaveTextContent("Thought for");
      rerender(
        <TurnActivityItem
          item={{ ...thought, lifecycle, payload: { summary: " " } }}
        />,
      );
      expect(container).toBeEmptyDOMElement();
    },
  );

  it.each(["codex", "claude-code", "pi"])(
    "renders normalized reasoning for %s session metadata only while the turn is live (renderer contract)",
    (bindingId) => {
      const page = chatPage("running");
      page.sessions = page.sessions.map((session) => ({
        ...session,
        bindingId: bindingId as never,
      }));
      page.turns[0].items = [
        {
          ...item("thoughtSummary", { summary: "Reasoning in progress" }),
          lifecycle: "streaming",
          terminalAt: null,
        },
      ];
      const props = {
        hasEarlier: false,
        loadingEarlier: false,
        historyError: null,
        projectRoots: [],
        retentionIncomplete: false,
      };
      const { rerender } = render(
        <AcpChatPresentation page={page} {...props} />,
      );
      expect(screen.getByText("Thinking")).toHaveClass("acp-live-shimmer");
      const completed = {
        ...page,
        turns: [
          { ...page.turns[0], state: "completed" as const, terminalAt: 20 },
        ],
      };
      rerender(<AcpChatPresentation page={completed} {...props} />);
      const disclosure = document.querySelector(
        ".chat-transcript-work__toggle",
      );
      if (disclosure) fireEvent.click(disclosure);
      expect(screen.queryByText("Thinking")).toBeNull();
      expect(screen.queryByText("Reasoning in progress")).toBeNull();
    },
  );

  it("presents Plan progress and human-readable entry states", () => {
    const plan = item("plan", {
      entries: [
        { label: "Inspect", state: "completed" },
        { label: "Implement", state: "inProgress" },
        { label: "Verify", state: "pending" },
        { label: "Publish", state: "failed" },
      ],
    });
    const { container } = render(<TurnActivityItem item={plan} />);

    const region = screen.getByRole("region", { name: "Agent plan" });
    expect(within(region).getByRole("status")).toHaveTextContent(
      "1 of 4 complete",
    );
    expect(region).toHaveTextContent("In progress");
    expect(region).not.toHaveTextContent("inProgress");
    expect(container.querySelector(".acp-plan")).toHaveAttribute(
      "data-activity-state",
      "failed",
    );
    expect(within(region).getByRole("list")).toBeVisible();
  });

  it("does not revive completed thinking as the live shimmer", () => {
    const thought = item("thoughtSummary", { summary: "Waiting on approval." });
    render(<TurnActivityItem item={thought} />);
    expect(screen.queryByText("Thinking")).toBeNull();
    expect(document.querySelector(".acp-live-shimmer")).toBeNull();
  });

  it("lists only the plan's steps, each with its state mark", () => {
    const plan = item("plan", {
      entries: [
        { label: "Inspect", state: "completed" },
        { label: "Implement", state: "inProgress" },
        { label: "Verify", state: "pending" },
        { label: "Publish", state: "failed" },
      ],
    });
    const { container } = render(<TurnActivityItem item={plan} />);
    const region = screen.getByRole("region", { name: "Agent plan" });
    const rows = [...region.querySelectorAll("li")];
    expect(rows.map((row) => row.getAttribute("data-plan-state"))).toEqual([
      "completed",
      "inProgress",
      "pending",
      "failed",
    ]);
    // Done and failed steps draw an icon; current and pending a ring.
    expect(rows.map((row) => Boolean(row.querySelector("svg")))).toEqual([
      true,
      false,
      false,
      true,
    ]);
    expect(rows[1]).toHaveTextContent("In progress");
    expect(within(region).queryByLabelText("Current activity")).toBeNull();
    expect(
      container.querySelector('[aria-live]:not([aria-live="off"])'),
    ).toBeNull();
  });

  it("keeps plan checklist done/dot icons strictly 15x15 without inheriting label flex: 1", async () => {
    const { readFileSync } = await import("node:fs");
    const { resolve } = await import("node:path");
    const css = readFileSync(
      resolve(process.cwd(), "src/features/chat/acp/acp-activity-cards.css"),
      "utf8",
    ).replace(/\/\*[\s\S]*?\*\//g, "");
    const plan = item("plan", {
      entries: [
        { label: "Inspect", state: "completed" },
        { label: "Implement", state: "inProgress" },
        { label: "Verify", state: "pending" },
      ],
    });
    const { container } = render(<TurnActivityItem item={plan} />);
    const done = container.querySelector<HTMLElement>(".acp-plan__done")!;
    const dot = container.querySelector<HTMLElement>(".acp-plan__dot")!;
    const label = [
      ...container.querySelectorAll<HTMLElement>(".acp-plan ol > li > span"),
    ].find((el) => el.textContent === "Inspect")!;

    const rules = [...css.matchAll(/([^{}@]+)\{([^{}]+)\}/g)].map((m) => ({
      selector: m[1].trim(),
      body: m[2],
    }));
    const flexGrowRules = rules.filter((r) => /\bflex\s*:\s*1\b/.test(r.body));
    expect(flexGrowRules.length).toBeGreaterThan(0);
    for (const rule of flexGrowRules) {
      expect(done.matches(rule.selector)).toBe(false);
      expect(dot.matches(rule.selector)).toBe(false);
    }
    expect(flexGrowRules.some((r) => label.matches(r.selector))).toBe(true);

    const iconRule = rules.find(
      (r) => done.matches(r.selector) && dot.matches(r.selector),
    );
    expect(iconRule?.body).toMatch(/\bwidth\s*:\s*15px\b/);
    expect(iconRule?.body).toMatch(/\bheight\s*:\s*15px\b/);
    expect(iconRule?.body).toMatch(/\bflex\s*:\s*(?:0 0 15px|none)\b/);
  });

  it("leaves a plan's running work to the Worked rows below it", () => {
    const plan = item("plan", {
      entries: [{ label: "Implement", state: "inProgress" }],
    });
    const page = {
      projectId: "project-1",
      chatId: "chat-1",
      title: "Plan detail",
      projectionRevision: "1",
      currentSessionId: "session-1",
      sessions: [],
      turns: [
        {
          id: "turn-1",
          sessionId: "session-1",
          runtimeEpoch: "1",
          ordinal: 1,
          state: "running",
          revision: "1",
          createdAt: 1,
          updatedAt: 2,
          terminalAt: null,
          items: [plan],
          activities: [],
        },
      ],
      nextCursor: null,
    } as unknown as AcpChatPage;
    const { rerender } = render(
      <AcpChatPresentation
        page={page}
        hasEarlier={false}
        loadingEarlier={false}
        historyError={null}
        projectRoots={[]}
        retentionIncomplete={false}
      />,
    );
    const working = {
      ...item("error", {
        code: "unused",
        message: "unused",
        recoverable: false,
      }),
      id: "tool-working",
      kind: "toolCall" as const,
      lifecycle: "streaming" as const,
      terminalAt: null,
      toolState: "inProgress" as const,
      payload: {
        presentation: {
          kind: "other" as const,
          rawKind: null,
          label: "Run tool",
          summary: null,
        },
        inputSummary: "Checking current state",
      },
    } as unknown as Extract<AcpItem, { kind: "toolCall" }>;
    const nextPage = {
      ...page,
      projectionRevision: "2" as never,
      turns: [
        {
          ...page.turns[0],
          revision: "2" as never,
          updatedAt: 3,
          items: [plan, working],
        },
      ],
    } as AcpChatPage;
    rerender(
      <AcpChatPresentation
        page={nextPage}
        hasEarlier={false}
        loadingEarlier={false}
        historyError={null}
        projectRoots={[]}
        retentionIncomplete={false}
      />,
    );
    const region = screen.getByRole("region", { name: "Agent plan" });
    expect(within(region).getByText("Implement")).toBeVisible();
    expect(within(region).queryByText("Run tool")).toBeNull();
    expect(screen.getByText("Run tool")).toBeVisible();
  });

  it("keeps recoverable and non-recoverable errors explicit", () => {
    const { rerender } = render(
      <TurnActivityItem
        item={item("error", {
          code: "PREVIEW_STOPPED",
          message: "Preview stopped safely.",
          recoverable: true,
        })}
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent("Retry available");

    rerender(
      <TurnActivityItem
        item={item("error", {
          code: "SESSION_LOST",
          message: "Inspect the Chat before continuing.",
          recoverable: false,
        })}
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent("Needs attention");
  });
});

it("shows no running tool in the plan of a failed turn", () => {
  const plan = item("plan", {
    entries: [{ label: "Implement", state: "inProgress" }],
  });
  const stuck = {
    ...item("error", { code: "unused", message: "unused", recoverable: false }),
    id: "tool-stuck",
    kind: "toolCall" as const,
    lifecycle: "streaming" as const,
    terminalAt: null,
    toolState: "inProgress" as const,
    payload: {
      presentation: {
        kind: "other" as const,
        rawKind: null,
        label: "Run tool",
        summary: null,
      },
      inputSummary: "Checking current state",
    },
  } as unknown as Extract<AcpItem, { kind: "toolCall" }>;
  const page = {
    projectId: "project-1",
    chatId: "chat-1",
    title: "Plan detail",
    projectionRevision: "1",
    currentSessionId: "session-1",
    sessions: [],
    turns: [
      {
        id: "turn-1",
        sessionId: "session-1",
        runtimeEpoch: "1",
        ordinal: 1,
        state: "failed",
        revision: "1",
        createdAt: 1,
        updatedAt: 2,
        terminalAt: 2,
        items: [plan, stuck],
        activities: [],
      },
    ],
    nextCursor: null,
  } as unknown as AcpChatPage;
  render(
    <AcpChatPresentation
      page={page}
      hasEarlier={false}
      loadingEarlier={false}
      historyError={null}
      projectRoots={[]}
      retentionIncomplete={false}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: /Worked for/ }));
  // A settled plan folds into its chip, with no live work under it.
  expect(screen.queryByRole("region", { name: "Agent plan" })).toBeNull();
  expect(screen.queryByLabelText("Current activity")).toBeNull();
  expect(document.querySelector(".acp-plan-chip")).toHaveTextContent(
    "0/1 steps",
  );
});

function settledPage(items: readonly AcpItem[]): AcpChatPage {
  return {
    projectId: "project-1",
    chatId: "chat-1",
    title: "Settled",
    projectionRevision: "1",
    currentSessionId: "session-1",
    sessions: [],
    turns: [
      {
        id: "turn-1",
        sessionId: "session-1",
        runtimeEpoch: "1",
        ordinal: 1,
        state: "completed",
        revision: "1",
        createdAt: 1_000,
        updatedAt: 9_000,
        terminalAt: 9_000,
        items,
        activities: [],
      },
    ],
    nextCursor: null,
  } as unknown as AcpChatPage;
}

const presentationProps = {
  hasEarlier: false,
  loadingEarlier: false,
  historyError: null,
  projectRoots: [],
  retentionIncomplete: false,
};

it("folds a settled plan into a step chip beside Worked for", () => {
  const plan = item("plan", {
    entries: [
      { label: "Inspect", state: "completed" },
      { label: "Implement", state: "completed" },
      { label: "Verify", state: "inProgress" },
    ],
  });
  const answer = {
    ...item("text", { role: "assistant", text: "Done." }),
    id: "answer" as never,
  };
  render(
    <AcpChatPresentation
      page={settledPage([plan, answer])}
      {...presentationProps}
    />,
  );
  expect(screen.queryByRole("region", { name: "Agent plan" })).toBeNull();
  const chip = document.querySelector(".acp-plan-chip");
  expect(chip).toHaveTextContent("2/3 steps");
  expect(chip?.parentElement).toHaveClass("chat-transcript-work");
});

it("keeps settled reasoning as a Thought for row that opens to its summary", () => {
  const thought = {
    ...item("thoughtSummary", { summary: "Checked the parser first." }),
    createdAt: 1_000,
    terminalAt: 5_000,
  };
  const answer = {
    ...item("text", { role: "assistant", text: "Done." }),
    id: "answer" as never,
  };
  render(
    <AcpChatPresentation
      page={settledPage([thought, answer])}
      {...presentationProps}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: /Worked for/ }));
  const row = screen.getByText("Thought for 4s").closest("details")!;
  expect(screen.getByText("Checked the parser first.")).not.toBeVisible();
  row.open = true;
  expect(screen.getByText("Checked the parser first.")).toBeVisible();
});
