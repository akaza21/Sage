import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../../app/store";
import { useAgentPaneViews } from "../../shared/state/agentPaneViews";
import { useChatArtifactsStore } from "../../shared/state/chatArtifactsStore";
import { ArtifactCards } from "../chat/acp/activity/ArtifactCard";
import { renderMarkdownPreview } from "../files/markdown/markdownPreview";
import { ArtifactSurface } from "./ArtifactSurface";
import {
  extractMarkdownHeadings,
  isPlaceholderLine,
  normalizeHarnessTone,
  resolveActiveBlockIndex,
} from "./artifactEditorialHelpers";
import { retainArtifactEventSync } from "./artifactSync";
import { chatTab } from "../../test/__tests__/factories";
import {
  clearTauriInternals,
  createTauriCallbackBridge,
} from "../../test/__tests__/tauri";
import type { ArtifactRecord } from "./types";

const invokeHandler = vi.hoisted(() => ({
  fn: async (_command: string, _args?: unknown): Promise<unknown> => null,
}));
let tauriBridge: ReturnType<typeof createTauriCallbackBridge> | null = null;

function installFakeTauriEdge() {
  tauriBridge = createTauriCallbackBridge((command, args) =>
    invokeHandler.fn(command, args),
  );
}

function emitNativeEvent(name: string, payload: unknown) {
  tauriBridge?.emitEvent(name, payload);
}

const initialWorkbench = useWorkbenchStore.getState();

const PROJECT_ID = "proj-live";
const CHAT_ID = "chat-live";

function makeRecord(overrides: Partial<ArtifactRecord> = {}): ArtifactRecord {
  const now = Date.UTC(2026, 11, 3, 12, 0, 0);
  return {
    id: "live-spec",
    projectId: PROJECT_ID,
    chatId: CHAT_ID,
    turnId: "turn-1",
    title: "Live Editorial Spec",
    kind: "markdown",
    summary: "Real-time section drafting",
    actionable: false,
    version: 1,
    requestedVersion: 1,
    unresolvedAnnotationCount: 0,
    resolvedAnnotationCount: 0,
    createdAt: now,
    updatedAt: now,
    filePath: null,
    content:
      "# Live Editorial Spec\n\n## Summary\n[Summary placeholder]\n\n## Architecture\n[Architecture placeholder]\n\n## Rollout\nShip across all harnesses.",
    versions: [
      {
        version: 1,
        title: "Live Editorial Spec",
        summary: "Initial outline",
        createdAt: now,
      },
    ],
    unresolvedAnnotations: [],
    annotations: [],
    ...overrides,
  };
}

beforeEach(() => {
  installFakeTauriEdge();
  invokeHandler.fn = async () => null;
  useAgentPaneViews.setState({
    views: [],
    selected: null,
    tab: null,
    opened: 0,
  });
  useChatArtifactsStore.setState({
    artifactsByChat: {},
    autoOpenArtifacts: true,
    preferencesLoaded: true,
  });
  useWorkbenchStore.setState(
    {
      ...initialWorkbench,
      project: { id: PROJECT_ID, name: "Sage", roots: [] } as never,
      projectTransitioning: false,
      activeTabId: CHAT_ID,
      tabs: [chatTab(CHAT_ID)],
      chatUiById: {},
      activateTab: vi.fn(async () => undefined),
    },
    false,
  );
});

afterEach(() => {
  clearTauriInternals();
  useWorkbenchStore.setState(initialWorkbench, true);
});

describe("artifactEditorialHelpers", () => {
  it("extracts heading outlines, detects bracket placeholders, matches active blocks, and normalizes harness tones", () => {
    const doc = renderMarkdownPreview(
      "# Title\n\n## Summary\n[Section placeholder]\n\n### Details\nReal patched paragraph text.",
    );
    const headings = extractMarkdownHeadings(doc.blocks);
    expect(headings.map((h) => [h.level, h.text])).toEqual([
      [1, "Title"],
      [2, "Summary"],
      [3, "Details"],
    ]);
    expect(isPlaceholderLine("[Section placeholder]")).toBe(true);
    expect(isPlaceholderLine("Normal sentence with [a link].")).toBe(false);
    expect(
      resolveActiveBlockIndex(
        doc.blocks,
        "Real patched paragraph text.",
        false,
      ),
    ).toBe(4);
    expect(resolveActiveBlockIndex(doc.blocks, null, true)).toBe(4);

    expect(normalizeHarnessTone("Claude")).toBe("claude");
    expect(normalizeHarnessTone("Codex")).toBe("codex");
    expect(normalizeHarnessTone("Pi")).toBe("pi");
    expect(normalizeHarnessTone("OpenCode")).toBe("opencode");
    expect(normalizeHarnessTone("Antigravity")).toBe("antigravity");
    expect(normalizeHarnessTone("Custom Harness")).toBe("agent");
  });
});

describe("Live real-time editorial artifacts & multi-harness caret", () => {
  it("auto-opens on mid-tool-call stream, renders live harness carets across harnesses, and updates inline chat cards", async () => {
    const stored = new Map<string, ArtifactRecord>();
    invokeHandler.fn = async (command: string, args?: unknown) => {
      const req =
        (args as { request?: Record<string, unknown> })?.request ?? {};
      if (command === "read_chat_artifact") {
        const hit = stored.get(String(req.artifactId));
        if (!hit) throw new Error("Not saved yet");
        return hit;
      }
      return null;
    };

    const release = retainArtifactEventSync();
    await waitFor(() =>
      expect(tauriBridge?.eventHandlers.get("artifact-stream-v1")?.size).toBe(
        1,
      ),
    );

    act(() => {
      emitNativeEvent("artifact-stream-v1", {
        projectId: PROJECT_ID,
        chatId: CHAT_ID,
        artifactId: "stream:tu-1",
        toolCallId: "tu-1",
        title: "Live Editorial Spec",
        kind: "markdown",
        summary: "Drafting outline",
        content:
          "# Live Editorial Spec\n\n## Summary\nStreaming summary from Claude right now.\n\n## Details\n[Details placeholder]",
        harnessLabel: "Claude",
        activeBlockText: "Streaming summary from Claude right now.",
        activeSectionOffset: 38,
        streaming: true,
        open: true,
      });
    });

    expect(useAgentPaneViews.getState().views).toEqual([
      expect.objectContaining({
        chatId: CHAT_ID,
        kind: "artifact",
        source: "stream:tu-1",
      }),
    ]);

    const streamSummary =
      useChatArtifactsStore.getState().artifactsByChat[CHAT_ID];
    expect(streamSummary).toHaveLength(1);

    const view = render(
      <>
        <ArtifactCards chatId={CHAT_ID} artifacts={streamSummary!} />
        <ArtifactSurface
          projectId={PROJECT_ID}
          chatId={CHAT_ID}
          artifactId="stream:tu-1"
        />
      </>,
    );

    expect(
      await screen.findByText("Streaming summary from Claude right now."),
    ).toBeVisible();
    expect(screen.getByText("Claude writing…")).toBeVisible();
    const claudeCaret = screen.getByRole("status", {
      name: "Claude is writing",
    });
    expect(claudeCaret).toHaveAttribute("data-harness", "claude");
    expect(
      view.container.querySelector(".artifact-editorial__placeholder"),
    ).toHaveTextContent("[Details placeholder]");
    expect(screen.getByText("Writing…")).toBeVisible();

    const committed = makeRecord({
      content:
        "# Live Editorial Spec\n\n## Summary\nStreaming summary from Claude right now.\n\n## Details\nCodex patched the details section cleanly.",
      version: 2,
      requestedVersion: 2,
    });
    stored.set("live-spec", committed);

    act(() => {
      emitNativeEvent("artifact-updated-v1", {
        artifact: committed,
        open: true,
        isNew: true,
        harnessLabel: "Codex",
        activeBlockText: "Codex patched the details section cleanly.",
        activeSectionOffset: 86,
        streaming: false,
      });
    });

    view.rerender(
      <ArtifactSurface
        projectId={PROJECT_ID}
        chatId={CHAT_ID}
        artifactId="live-spec"
      />,
    );

    expect(
      await screen.findByText("Codex patched the details section cleanly."),
    ).toBeVisible();
    const codexCaret = await screen.findByRole("status", {
      name: "Codex updated",
    });
    expect(codexCaret).toHaveAttribute("data-harness", "codex");

    act(() => {
      window.dispatchEvent(
        new CustomEvent("sage:artifact-live", {
          detail: {
            projectId: PROJECT_ID,
            chatId: CHAT_ID,
            artifactId: "live-spec",
            harnessLabel: "Antigravity",
            activeBlockText: "Codex patched the details section cleanly.",
            activeSectionOffset: 86,
            streaming: true,
            updatedAt: Date.now() + 100,
          },
        }),
      );
    });

    const agCaret = await screen.findByRole("status", {
      name: "Antigravity is writing",
    });
    expect(agCaret).toHaveAttribute("data-harness", "antigravity");
    release();
  });

  it("supports zoom stepping, ToC outline keyboard navigation, and Close control", async () => {
    const rec = makeRecord();
    invokeHandler.fn = async (command: string) => {
      if (command === "read_chat_artifact") return rec;
      return null;
    };
    const onClose = vi.fn();
    const scrollSpy = vi.fn();
    HTMLElement.prototype.scrollIntoView = scrollSpy;

    const { container } = render(
      <ArtifactSurface
        projectId={PROJECT_ID}
        chatId={CHAT_ID}
        artifactId="live-spec"
        onClose={onClose}
      />,
    );

    expect(
      await screen.findByRole("heading", {
        level: 1,
        name: "Live Editorial Spec",
      }),
    ).toBeVisible();

    const zoomIn = screen.getByRole("button", { name: "Zoom in" });
    const zoomOut = screen.getByRole("button", { name: "Zoom out" });
    fireEvent.click(zoomIn);
    expect(
      screen.getByRole("button", { name: "Zoom 115%, click to reset" }),
    ).toHaveTextContent("115%");
    const canvas = container.querySelector(
      ".artifact-editorial__canvas",
    ) as HTMLElement;
    expect(canvas.style.getPropertyValue("--artifact-zoom")).toBe("1.15");

    fireEvent.click(
      screen.getByRole("button", { name: "Zoom 115%, click to reset" }),
    );
    expect(canvas.style.getPropertyValue("--artifact-zoom")).toBe("1");
    fireEvent.click(zoomOut);
    expect(canvas.style.getPropertyValue("--artifact-zoom")).toBe("0.85");

    const tocTrigger = screen.getByRole("button", {
      name: "Table of contents",
    });
    fireEvent.click(tocTrigger);
    const dialog = screen.getByRole("dialog", { name: "Document outline" });
    expect(dialog).toBeVisible();
    const archItem = screen.getByRole("button", { name: "Architecture" });
    fireEvent.keyDown(dialog, { key: "ArrowDown" });
    fireEvent.click(archItem);
    expect(scrollSpy).toHaveBeenCalled();
    expect(
      screen.queryByRole("dialog", { name: "Document outline" }),
    ).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Close artifact" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
