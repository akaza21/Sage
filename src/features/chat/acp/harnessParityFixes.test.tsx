import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import type {
  AcpChatPage,
  AcpItem,
  ToolPresentation,
} from "../../../domain/acp";
import { projectRecentAgents } from "../../../workbench/agentArtifactTabPresentation";
import { AcpChatPresentation } from "./AcpChatPresentation";
import { page, textItem } from "./acpProjection.fixture";
import { ToolItem } from "./ToolItem";
import { TurnActivityItem } from "./TurnActivityItem";

afterEach(cleanup);

function makeTool(
  id: string,
  ordinal: number,
  presentation: ToolPresentation,
  toolState: Extract<AcpItem, { kind: "toolCall" }>["toolState"] = "completed",
  outputSummary: string | null = null,
): Extract<AcpItem, { kind: "toolCall" }> {
  return {
    ...textItem(),
    id,
    ordinal,
    kind: "toolCall",
    lifecycle: toolState === "failed" ? "failed" : "completed",
    toolState,
    terminalAt: 3_000,
    payload: { presentation, inputSummary: null, outputSummary },
  } as Extract<AcpItem, { kind: "toolCall" }>;
}

describe("harness parity UI fixes", () => {
  it("does not invert chronology when a turn ends with a tool call after assistant commentary", async () => {
    const commentary = {
      ...textItem(),
      id: "assistant-before-tool",
      ordinal: 1,
      payload: { role: "assistant" as const, text: "Checking the file first." },
    } as unknown as AcpItem;
    const trailingTool = makeTool(
      "trailing-read",
      2,
      { kind: "read", label: "Read src/app.ts", resources: [] },
      "completed",
    );
    const projection: AcpChatPage = page("completed");
    projection.turns = [
      {
        ...projection.turns[0]!,
        createdAt: 1_000,
        terminalAt: 5_000,
        items: [commentary, trailingTool],
      },
    ];

    render(
      <AcpChatPresentation
        page={projection}
        projectRoots={[]}
        retentionIncomplete={false}
        hasEarlier={false}
        loadingEarlier={false}
        historyError={null}
        onLoadEarlier={() => {}}
      />,
    );

    // Pre-tool commentary must stay inside the Worked-for summary rather than
    // being pulled below it as a trailing final answer.
    const workedFor = screen.getByRole("button", { name: /Worked for/i });
    expect(screen.queryByText("Checking the file first.")).toBeNull();
    expect(screen.queryByRole("group", { name: "Message actions" })).toBeNull();
    fireEvent.click(workedFor);
    await waitFor(() => {
      expect(screen.getByText("Checking the file first.")).toBeTruthy();
    });
  });

  it("renders ThoughtRow summaries as Markdown instead of raw markup", async () => {
    const thought = {
      ...textItem(),
      id: "thought-md",
      kind: "thoughtSummary",
      lifecycle: "completed",
      createdAt: 1_000,
      terminalAt: 3_000,
      payload: {
        summary: "Inspecting **Codex** `fileChange` patches.",
      },
    } as unknown as Extract<AcpItem, { kind: "thoughtSummary" }>;

    const { container } = render(<TurnActivityItem item={thought} />);
    await waitFor(
      () => {
        const strong = container.querySelector(".acp-thought-summary strong");
        expect(strong?.textContent).toBe("Codex");
        const code = container.querySelector(".acp-thought-summary code");
        expect(code?.textContent).toBe("fileChange");
      },
      { timeout: 5_000 },
    );
  });

  it("keeps failed and cancelled subagent tool calls visible in projectRecentAgents", () => {
    const failedSubagent = makeTool(
      "sub-failed",
      1,
      { kind: "subagent", label: "Audit usage", activityId: null },
      "failed",
    );
    const stoppedSubagent = makeTool(
      "sub-stopped",
      2,
      { kind: "subagent", label: "Check diffs", activityId: null },
      "cancelled",
    );
    const projection: AcpChatPage = page("completed");
    projection.turns = [
      {
        ...projection.turns[0]!,
        items: [failedSubagent, stoppedSubagent],
      },
    ];

    const agents = projectRecentAgents(projection, projection.chatId);
    expect(agents.map((a) => [a.label, a.status])).toEqual([
      ["Audit usage", "failed"],
      ["Check diffs", "stopped"],
    ]);
  });

  it("shows error output alerts on failed search and imageView tools", () => {
    const failedSearch = makeTool(
      "search-err",
      1,
      {
        kind: "search",
        label: "Search foo",
        querySummary: "foo",
        resources: [],
        matchCount: null,
        truncated: false,
      },
      "failed",
      "Regex syntax error",
    );
    const { container } = render(<ToolItem item={failedSearch} />);
    const alert = container.querySelector(".acp-tool-error[role='alert']");
    expect(alert).not.toBeNull();
    expect(alert?.textContent).toContain("Regex syntax error");
  });
});
