import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ToolItem } from "./ToolItem";
import type { AcpItem } from "../../../../domain/acp";

function executeToolItem(
  overrides: Partial<Extract<AcpItem, { kind: "toolCall" }>["payload"]> = {},
  execOverrides: Record<string, unknown> = {},
): Extract<AcpItem, { kind: "toolCall" }> {
  return {
    id: "tool-1" as never,
    projectId: "proj-1" as never,
    chatId: "chat-1" as never,
    sessionId: "sess-1" as never,
    turnId: "turn-1" as never,
    runtimeEpoch: "1" as never,
    ordinal: 0,
    origin: "primary",
    activityId: null,
    lifecycle: "completed",
    revision: "1" as never,
    createdAt: 100,
    updatedAt: 200,
    terminalAt: 200,
    kind: "toolCall",
    toolState: "completed",
    payload: {
      inputSummary: "cargo test --workspace",
      outputSummary: "test result: ok.\n",
      presentation: {
        kind: "execute",
        label: "cargo test",
        summary: null,
        cwd: null,
        exitCode: 0,
        outputTail: "test result: ok.\n",
        outputTruncated: true,
        resources: [],
        activity: "ordinary",
        ...execOverrides,
      },
      ...overrides,
    },
  };
}

describe("ToolCommandFrame head+tail truncation & ToolItemDetails memoization", () => {
  it("renders head, omission bar with MB/line counts, and tail", () => {
    const item = executeToolItem(
      { outputSummary: "tail line 99999\n" },
      {
        outputHead: "head line 00000\n",
        outputTruncated: true,
        outputTotalBytes: 5_242_880,
        outputOmittedBytes: 5_138_022,
        outputOmittedLines: 61_204,
      },
    );
    const { container } = render(<ToolItem item={item} />);
    expect(screen.getByText("head line 00000")).toBeVisible();
    expect(screen.getByText("tail line 99999")).toBeVisible();
    const bar = container.querySelector("[data-output-truncated]");
    expect(bar?.textContent).toBe("⋯ 4.9 MB / 61,204 lines omitted ⋯");
  });

  it("strips legacy [output truncated] prefix when rendering the omission bar", () => {
    const item = executeToolItem(
      { outputSummary: "[output truncated] final line\n" },
      { outputTruncated: true },
    );
    const { container } = render(<ToolItem item={item} />);
    const bar = container.querySelector("[data-output-truncated]");
    expect(bar?.textContent).toBe("⋯ Output truncated ⋯");
    expect(container.textContent).not.toContain("[output truncated]");
    expect(screen.getByText("final line")).toBeVisible();
  });

  it("memoizes JSON.parse in ToolItemDetails across re-renders with identical MCP output", () => {
    const parseSpy = vi.spyOn(JSON, "parse");
    const mcpItem: Extract<AcpItem, { kind: "toolCall" }> = {
      ...executeToolItem(),
      payload: {
        inputSummary: null,
        outputSummary: '{"ok":true,"count":3}',
        presentation: {
          kind: "mcp",
          label: "query",
          serverLabel: "db",
          toolLabel: "query",
          argumentsSummary: null,
          resultSummary: null,
        },
      },
    };
    try {
      const { rerender } = render(<ToolItem item={mcpItem} />);
      const initialCalls = parseSpy.mock.calls.length;
      expect(initialCalls).toBe(1);
      rerender(<ToolItem item={{ ...mcpItem }} />);
      expect(parseSpy.mock.calls.length).toBe(initialCalls);
    } finally {
      parseSpy.mockRestore();
    }
  });
});
