import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AcpItem } from "../../../../domain/acp";
import {
  clearTauriInternals,
  installTauriInternals,
} from "../../../../test/__tests__/tauri";
import { ToolItem } from "./ToolItem";
import { setExpandedSpillItem } from "./toolCommandContent";

const native = vi.hoisted(() => ({
  slices: new Map<string, string>(),
  available: true,
  calls: [] as Record<string, unknown>[],
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (
    command: string,
    args: { request: Record<string, unknown> },
  ) => {
    if (command !== "get_acp_tool_output_slice") {
      throw new Error(`unexpected command ${command}`);
    }
    const req = args.request;
    native.calls.push(req);
    if (!native.available) {
      throw {
        kind: "unavailable",
        reason: "capabilityUnavailable",
        message: "Full output is no longer available.",
      };
    }
    const full = native.slices.get(String(req.itemId)) ?? "";
    const cursor = Number(req.cursor ?? 0);
    const maxBytes = Number(req.maxBytes ?? 65_536);
    const chunk = full.slice(cursor, cursor + Math.min(maxBytes, 12));
    return {
      text: chunk,
      start: cursor,
      next: cursor + chunk.length,
      dropped: 0,
      size: full.length,
    };
  },
}));

const DIGEST = "a".repeat(64);

function spilledToolItem(id: string): Extract<AcpItem, { kind: "toolCall" }> {
  return {
    id: id as never,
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
      inputSummary: "cargo test",
      outputSummary: "tail line\n",
      presentation: {
        kind: "execute",
        label: "cargo test",
        summary: null,
        cwd: null,
        exitCode: 0,
        outputTail: "tail line\n",
        outputTruncated: true,
        outputHead: "head line\n",
        outputTotalBytes: 24,
        outputOmittedBytes: 12,
        outputOmittedLines: 2,
        outputSpill: { digest: DIGEST, totalBytes: 24, lines: 4 },
        resources: [],
        activity: "ordinary",
      },
    },
  };
}

describe("ToolOutputSliceViewer lazy slice loading & single-expanded-item cap", () => {
  beforeEach(() => {
    installTauriInternals();
    native.slices.clear();
    native.calls = [];
    native.available = true;
    setExpandedSpillItem("chat-1", null);
  });

  afterEach(() => {
    setExpandedSpillItem("chat-1", null);
    clearTauriInternals();
  });

  it("loads slices lazily on click, pages forward, and enforces max 1 expanded item per chat", async () => {
    native.slices.set("tool-1", "FIRST_SLICE_SECOND_SLICE");
    native.slices.set("tool-2", "OTHER_TOOL_FULL_OUTPUT!!");

    const { rerender } = render(
      <>
        <ToolItem item={spilledToolItem("tool-1")} />
        <ToolItem item={spilledToolItem("tool-2")} />
      </>,
    );

    const buttons = screen.getAllByRole("button", { name: "Load full output" });
    expect(buttons).toHaveLength(2);
    expect(native.calls).toHaveLength(0);

    fireEvent.click(buttons[0]!);
    expect(await screen.findByText("FIRST_SLICE_")).toBeVisible();
    expect(native.calls).toHaveLength(1);
    expect(native.calls[0]).toMatchObject({
      projectId: "proj-1",
      chatId: "chat-1",
      sessionId: "sess-1",
      itemId: "tool-1",
      digest: DIGEST,
      cursor: 0,
    });

    fireEvent.click(screen.getByRole("button", { name: "Load next slice" }));
    expect(await screen.findByText("FIRST_SLICE_SECOND_SLICE")).toBeVisible();
    expect(native.calls).toHaveLength(2);

    // Re-rendering with a fresh item object preserves loaded slices without refetching.
    rerender(
      <>
        <ToolItem item={spilledToolItem("tool-1")} />
        <ToolItem item={spilledToolItem("tool-2")} />
      </>,
    );
    expect(screen.getByText("FIRST_SLICE_SECOND_SLICE")).toBeVisible();
    expect(native.calls).toHaveLength(2);

    // Expanding tool-2 automatically collapses tool-1 (max 1 expanded per chat).
    fireEvent.click(screen.getByRole("button", { name: "Load full output" }));
    expect(await screen.findByText("OTHER_TOOL_F")).toBeVisible();
    expect(screen.queryByText("FIRST_SLICE_SECOND_SLICE")).toBeNull();

    // Collapse unmounts the viewer.
    fireEvent.click(screen.getByRole("button", { name: "Collapse" }));
    expect(
      screen.queryByRole("region", { name: "Full tool output" }),
    ).toBeNull();
  });

  it("shows honest unavailable message when spill blob was evicted", async () => {
    native.available = false;
    render(<ToolItem item={spilledToolItem("tool-1")} />);
    fireEvent.click(screen.getByRole("button", { name: "Load full output" }));
    expect(
      await screen.findByText("Full output no longer available"),
    ).toBeVisible();
  });
});
