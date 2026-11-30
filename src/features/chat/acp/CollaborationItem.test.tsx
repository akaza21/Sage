import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type { AcpItem } from "../../../domain/acp";
import { safeItem } from "../../../services/acpDesktopResponseItems";
import {
  subagentPaneForPage,
  type SubagentPaneTarget,
  useSubagentPaneStore,
} from "../../../app/subagentPaneStore";
import { CollaborationItem } from "./CollaborationItem";

afterEach(cleanup);

describe("CollaborationItem", () => {
  it.each(["running", "completed"])(
    "names a non-BMP %s child beside its neutral icon, never its initial",
    (state) => {
      const item = {
        kind: "collaboration",
        lifecycle: "completed",
        payload: {
          activityId: "activity",
          label: "spawnAgent",
          summary: "",
          receiverLabels: ["𐐀gent"],
          operation: "spawnAgent",
          agentKeys: ["child"],
          agentStates: [["child", state]],
        },
      } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
      const { container } = render(<CollaborationItem item={item} />);
      expect(container.querySelector(".acp-subagent-row__glyph")).toBeNull();
      expect(container.querySelector(".acp-subagent-row")).toHaveTextContent(
        "𐐀gent",
      );
      expect(container.querySelector(".acp-subagent-row")).toHaveAttribute(
        "data-state",
        state === "running" ? "started working" : "finished",
      );
    },
  );
  it.each([
    { labels: ["", ""], participants: null },
    { labels: ["", "Bob"], participants: "Participants: Bob" },
    { labels: ["  ", "Bob", ""], participants: "Participants: Bob" },
  ])(
    "omits blank fallback participants from $labels",
    ({ labels, participants }) => {
      const item = {
        kind: "collaboration",
        lifecycle: "completed",
        payload: {
          activityId: null,
          label: "wait",
          summary: "Waiting for children",
          receiverLabels: labels,
          operation: "wait",
          agentKeys: ["unknown", "known"],
          agentStates: [],
        },
      } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
      render(<CollaborationItem item={item} />);
      if (participants)
        expect(screen.getByText(participants)).toBeInTheDocument();
      else expect(screen.queryByText(/Participants:/)).toBeNull();
    },
  );

  it("opens an owner-scoped Subagent tab from a verified row", () => {
    useSubagentPaneStore.getState().clear();
    const item = safeItem({
      id: "spawn-1",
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
      kind: "collaboration",
      toolState: null,
      payload: {
        activityId: "activity-1",
        label: "spawnAgent",
        summary: "",
        receiverLabels: ["Reviewer"],
        operation: "spawnAgent",
        agentKeys: ["thread-secret"],
        agentStates: [["thread-secret", "running"]],
      },
    });
    if (item?.kind !== "collaboration") throw new Error("Rejected fixture");
    render(<CollaborationItem item={item} />);
    fireEvent.click(
      screen.getByRole("button", { name: "Open Subagent: Reviewer" }),
    );
    expect(useSubagentPaneStore.getState().open).toEqual({
      owner: {
        projectId: "project-1",
        chatId: "chat-1",
        sessionId: "session-1",
      },
      itemId: "spawn-1",
      agentKey: "thread-secret",
    });
  });
  it("shows a verified spawn as a compact working row without exposing thread IDs", () => {
    const item = {
      kind: "collaboration",
      lifecycle: "completed",
      payload: {
        activityId: "activity-1",
        label: "spawnAgent",
        summary: "",
        receiverLabels: [],
        operation: "spawnAgent",
        agentKey: null,
        agentKeys: ["secret-thread-id"],
        agentStates: [["secret-thread-id", "running"]],
      },
    } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
    render(<CollaborationItem item={item} />);
    expect(
      screen.getByRole("status", { name: "Subagent started working" }),
    ).toHaveTextContent("StartedSubagentWaiting for subagent");
    expect(screen.queryByText(/secret-thread-id/)).toBeNull();
  });

  it("does not claim a failed or unverified spawn started working", () => {
    for (const state of ["errored", "notFound", "shutdown", "interrupted"]) {
      const item = {
        kind: "collaboration",
        lifecycle: "completed",
        payload: {
          activityId: "activity-1",
          label: "spawnAgent",
          summary: "",
          receiverLabels: [],
          operation: "spawnAgent",
          agentKeys: ["thread-1"],
          agentStates: [["thread-1", state]],
        },
      } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
      const { unmount } = render(<CollaborationItem item={item} />);
      expect(screen.queryByText(/Started|started working/)).toBeNull();
      expect(screen.getByRole("status")).toHaveTextContent(
        /Failed to start|Stopped/,
      );
      if (state === "errored" || state === "notFound")
        expect(screen.queryByRole("button")).toBeNull();
      unmount();
    }
  });

  it("settles a background spawn row from the outcome the parent projection reports", () => {
    for (const [state, wording] of [
      ["completed", "Sleep then report finished"],
      ["unknown", "Sleep then report outcome unknown"],
    ]) {
      const item = {
        kind: "collaboration",
        lifecycle: "started",
        payload: {
          activityId: null,
          label: "Subagent",
          summary: "",
          receiverLabels: ["Sleep then report"],
          operation: "spawnAgent",
          agentKeys: ["toolu_bg"],
          agentStates: [["toolu_bg", state]],
        },
      } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
      const { unmount } = render(<CollaborationItem item={item} />);
      expect(screen.getByRole("status", { name: wording })).toBeVisible();
      expect(screen.queryByText(/started working/)).toBeNull();
      unmount();
    }
  });

  it("shows an interrupted child as stopped", () => {
    const item = {
      kind: "collaboration",
      lifecycle: "completed",
      payload: {
        activityId: "activity-1",
        label: "Code review",
        summary: "",
        receiverLabels: [],
        operation: "interrupted",
        agentKey: "thread-1",
        agentKeys: [],
        agentStates: [],
      },
    } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
    render(<CollaborationItem item={item} />);
    expect(
      screen.getByRole("status", { name: "Code review stopped" }),
    ).toBeVisible();
  });

  it("shows an emitted completed child activity by its supplied name", () => {
    const item = {
      kind: "collaboration",
      lifecycle: "completed",
      payload: {
        activityId: null,
        label: "Reviewer",
        summary: "",
        receiverLabels: [],
        operation: "completed",
        agentKey: "child-1",
        agentKeys: [],
        agentStates: [],
      },
    } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
    render(<CollaborationItem item={item} />);
    expect(
      screen.getByRole("status", { name: "Reviewer finished" }),
    ).toBeVisible();
    expect(screen.queryByText(/started working/)).toBeNull();
  });

  it("groups verified completions with available display names", () => {
    const item = safeItem({
      id: "wait-1",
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
      kind: "collaboration",
      toolState: null,
      payload: {
        activityId: "activity-2",
        label: "wait",
        summary: "",
        receiverLabels: ["A", "B", "C"],
        operation: "wait",
        agentKeys: ["id-a", "id-b", "id-c"],
        agentStates: [
          ["id-a", "completed"],
          ["id-b", "completed"],
          ["id-c", "completed"],
        ],
      },
    });
    if (item?.kind !== "collaboration")
      throw new Error("Projected completion was rejected.");
    render(<CollaborationItem item={item} />);
    expect(
      screen.queryByRole("button", { name: /A, B and C finished/ }),
    ).toBeNull();
    expect(
      screen.getByRole("status", { name: "A, B and C finished" }),
    ).toBeVisible();
    expect(
      screen.getAllByRole("button", { name: /^Open Subagent: [ABC]$/ }),
    ).toHaveLength(3);
    expect(document.querySelectorAll(".acp-subagent-row__glyph")).toHaveLength(
      0,
    );
    expect(document.querySelectorAll(".acp-subagent-row__check")).toHaveLength(
      3,
    );
    expect(screen.queryByText(/id-a/)).toBeNull();
  });

  it("does not route one completed child from a grouped event", () => {
    const item = {
      id: "group-1",
      kind: "collaboration",
      lifecycle: "completed",
      payload: {
        activityId: "activity-1",
        label: "wait",
        summary: "",
        receiverLabels: ["A", "B"],
        operation: "wait",
        agentKey: "id-a",
        agentKeys: ["id-a", "id-b"],
        agentStates: [
          ["id-b", "completed"],
          ["id-a", "running"],
        ],
      },
    } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
    render(<CollaborationItem item={item} />);
    expect(screen.getByRole("status", { name: "B finished" })).toBeVisible();
    expect(screen.getByText("B")).toBeVisible();
    expect(screen.queryByRole("button", { name: /B/ })).toBeNull();
  });

  it("uses neutral check and spinner icons cleanly for settled children", () => {
    const item = {
      id: "group-colours",
      kind: "collaboration",
      lifecycle: "completed",
      payload: {
        activityId: "activity-1",
        label: "wait",
        summary: "",
        receiverLabels: ["A", "B", "C"],
        operation: "wait",
        agentKeys: ["id-a", "id-b", "id-c"],
        agentStates: [
          ["id-a", "running"],
          ["id-b", "completed"],
          ["id-c", "completed"],
        ],
      },
    } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
    render(<CollaborationItem item={item} />);
    expect(
      screen.getByRole("status", { name: "B and C finished" }),
    ).toBeVisible();
    expect(document.querySelectorAll(".acp-subagent-row__glyph")).toHaveLength(
      0,
    );
    expect(document.querySelectorAll(".acp-subagent-row__check")).toHaveLength(
      2,
    );
  });

  it("does not route conflicting singular child identities", () => {
    const item = {
      id: "conflict-1",
      kind: "collaboration",
      lifecycle: "completed",
      payload: {
        activityId: "activity-1",
        label: "Reviewer",
        summary: "",
        receiverLabels: [],
        operation: "started",
        agentKey: "child-a",
        agentKeys: ["child-b"],
        agentStates: [["child-b", "running"]],
      },
    } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
    render(<CollaborationItem item={item} />);
    expect(
      screen.getByRole("status", { name: "Reviewer started working" }),
    ).toBeVisible();
    expect(screen.getByText("Reviewer")).toBeVisible();
    expect(screen.queryByRole("button", { name: /Reviewer/ })).toBeNull();
  });

  it("projects harness-owned collaboration without creating Sage controls", () => {
    const label =
      "Coordinate the independent accessibility review across every visible workbench surface";
    const item = {
      kind: "collaboration",
      lifecycle: "streaming",
      payload: {
        activityId: "activity-1",
        label,
        summary: "Harness activity completed.",
        receiverLabels: ["Reviewer", "Builder"],
      },
    } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
    render(<CollaborationItem item={item} />);
    const collaboration = screen.getByRole("group", {
      name: `Harness collaboration: ${label}`,
      description: "Read-only activity owned and scheduled by the harness",
    });
    expect(collaboration).toHaveTextContent("Participants: Reviewer, Builder");
    expect(
      within(collaboration).getByText("Collaboration"),
    ).toBeInTheDocument();
    expect(within(collaboration).getByText(label)).toHaveAttribute(
      "title",
      label,
    );
    expect(screen.getByRole("status", { name: "Active" })).toHaveAttribute(
      "data-lifecycle",
      "streaming",
    );
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });

  it("gives each grouped name its own target and opens that specific child", () => {
    useSubagentPaneStore.getState().clear();
    const spawn = (id: string, name: string) =>
      safeItem({
        id: `spawn-${id}`,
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
        kind: "collaboration",
        toolState: null,
        payload: {
          activityId: "activity-1",
          label: "spawnAgent",
          summary: "",
          receiverLabels: [name],
          operation: "spawnAgent",
          agentKeys: [id],
          agentStates: [[id, "running"]],
        },
      }) as Extract<AcpItem, { kind: "collaboration" }>;
    const items = [
      spawn("math", "Count math"),
      spawn("readme", "Count readme"),
    ];
    const { container } = render(
      <CollaborationItem item={items[0]} items={items} />,
    );
    expect(
      screen.getByRole("status", {
        name: "Count math and Count readme started working",
      }),
    ).toHaveTextContent("Waiting for subagent");
    const buttons = screen.getAllByRole("button");
    expect(buttons.map((button) => button.getAttribute("aria-label"))).toEqual([
      "Open Subagent: Count math",
      "Open Subagent: Count readme",
    ]);
    expect(container.querySelector("details, summary")).toBeNull();
    expect(container.querySelector(".acp-live-shimmer")).toBeNull();
    expect(container.querySelector(".acp-subagent-row__done")).toBeNull();
    fireEvent.click(buttons[1]);
    expect(useSubagentPaneStore.getState()).toMatchObject({
      open: {
        owner: {
          projectId: "project-1",
          chatId: "chat-1",
          sessionId: "session-1",
        },
        itemId: "spawn-readme",
        agentKey: "readme",
      },
      selected: true,
    });
    expect(useSubagentPaneStore.getState().tabs).toHaveLength(1);
    fireEvent.click(buttons[0]);
    expect(useSubagentPaneStore.getState().tabs).toHaveLength(2);
  });

  it("resolves a grouped event's key to that child's own spawn in the same session", () => {
    const owner = {
      projectId: "project-1",
      chatId: "chat-1",
      sessionId: "session-1",
    } as unknown as SubagentPaneTarget["owner"];
    const collaboration = (id: string, payload: object) => ({
      ...owner,
      id,
      kind: "collaboration",
      payload: { receiverLabels: [], agentStates: [], ...payload },
    });
    const page = {
      projectId: "project-1",
      chatId: "chat-1",
      turns: [
        {
          sessionId: "session-1",
          items: [
            collaboration("spawn-a", {
              operation: "spawnAgent",
              agentKeys: ["id-a"],
            }),
            collaboration("spawn-b", {
              operation: "spawnAgent",
              agentKeys: ["id-b"],
            }),
            collaboration("wait", {
              operation: "wait",
              agentKeys: ["id-a", "id-b"],
            }),
          ],
        },
      ],
    } as unknown as Parameters<typeof subagentPaneForPage>[1];
    const target = { owner, itemId: "wait", agentKey: "id-b" };
    expect(subagentPaneForPage(target, page)).toEqual({
      owner,
      itemId: "spawn-b",
      agentKey: "id-b",
    });
    expect(
      subagentPaneForPage({ ...target, agentKey: "id-unknown" }, page),
    ).toBeNull();
    expect(
      subagentPaneForPage(
        {
          ...target,
          owner: { ...owner, sessionId: "session-2" as typeof owner.sessionId },
        },
        page,
      ),
    ).toBeNull();
  });

  it("routes each named child of one grouped completion by its own key", () => {
    useSubagentPaneStore.getState().clear();
    const item = safeItem({
      id: "wait-2",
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
      kind: "collaboration",
      toolState: null,
      payload: {
        activityId: "activity-2",
        label: "wait",
        summary: "",
        receiverLabels: ["A", "B", "C", "D", "E"],
        operation: "wait",
        agentKeys: ["id-a", "id-b", "id-c", "id-d", "id-e"],
        agentStates: ["a", "b", "c", "d", "e"].map((key) => [
          `id-${key}`,
          "completed",
        ]),
      },
    });
    if (item?.kind !== "collaboration") throw new Error("Rejected fixture");
    render(<CollaborationItem item={item} />);
    expect(
      screen.getByRole("status", { name: "A, B and 3 more finished" }),
    ).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Open Subagent: B" }));
    expect(useSubagentPaneStore.getState().open?.agentKey).toBe("id-b");
    fireEvent.click(screen.getByRole("button", { name: "Open Subagent: E" }));
    expect(useSubagentPaneStore.getState()).toMatchObject({
      open: { agentKey: "id-e" },
      selected: true,
    });
    expect(useSubagentPaneStore.getState().tabs).toHaveLength(2);
  });

  it("renders expandable Message from <name> disclosure when child result summary is available", () => {
    const items = [
      safeItem({
        id: "spawn-1",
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
        kind: "collaboration",
        toolState: null,
        payload: {
          activityId: "activity-1",
          label: "spawnAgent",
          summary: "",
          receiverLabels: ["Code Summarizer"],
          operation: "spawnAgent",
          agentKeys: ["child-1"],
          agentStates: [["child-1", "running"]],
        },
      }),
      safeItem({
        id: "done-1",
        projectId: "project-1",
        chatId: "chat-1",
        sessionId: "session-1",
        turnId: "turn-1",
        runtimeEpoch: "1",
        ordinal: 2,
        origin: "primary",
        activityId: null,
        lifecycle: "completed",
        revision: "2",
        createdAt: 3,
        updatedAt: 4,
        terminalAt: 4,
        kind: "collaboration",
        toolState: null,
        payload: {
          activityId: "activity-1",
          label: "Code Summarizer",
          summary: "Root layout exposes two modes.",
          receiverLabels: [],
          operation: "completed",
          agentKey: "child-1",
          agentKeys: [],
          agentStates: [],
        },
      }),
    ] as unknown as Extract<AcpItem, { kind: "collaboration" }>[];
    render(<CollaborationItem item={items[0]} items={items} />);
    expect(screen.queryByText("Waiting for subagent")).toBeNull();
    const summary = screen.getByText("Message from Code Summarizer");
    expect(summary).toBeVisible();
    const details = summary.closest("details")!;
    expect(details.open).toBe(false);
    fireEvent.click(summary);
    expect(screen.getByText("Root layout exposes two modes.")).toBeVisible();
  });

  it("shows Done status badge and task preview on a settled spawnAgent card", () => {
    const spawn = {
      id: "spawn-preview",
      kind: "collaboration",
      lifecycle: "completed",
      projectId: "p-1",
      chatId: "c-1",
      sessionId: "s-1",
      payload: {
        activityId: "activity-preview",
        label: "spawn_agent",
        summary: "Inspect tool activity layout",
        receiverLabels: ["Code Reviewer"],
        operation: "spawnAgent",
        agentKey: "child-preview",
        agentKeys: ["child-preview"],
        agentStates: [["child-preview", "completed"]],
      },
    } as unknown as Extract<AcpItem, { kind: "collaboration" }>;
    render(<CollaborationItem item={spawn} />);
    expect(screen.getByText("Done")).toBeVisible();
    expect(
      screen.getByRole("button", { name: "Open Subagent: Code Reviewer" }),
    ).toBeVisible();
    expect(screen.getByText("Inspect tool activity layout")).toBeVisible();
  });
});
