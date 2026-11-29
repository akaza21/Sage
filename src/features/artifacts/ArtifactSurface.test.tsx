import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../../app/store";
import { useChatArtifactsStore } from "../../workbench/chatArtifactsStore";
import { ArtifactSurface } from "./ArtifactSurface";
import type { ArtifactAnnotation, ArtifactRecord } from "./types";

const invokeEdge = vi.hoisted(() => vi.fn());
const listenEdge = vi.hoisted(() => vi.fn(async () => () => undefined));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeEdge,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: listenEdge,
}));

const initialWorkbench = useWorkbenchStore.getState();
const tauriGlobals = window as Window & { __TAURI_INTERNALS__?: unknown };

const PROJECT_ID = "proj-art";
const CHAT_ID = "chat-art";

function makeRecordState(): {
  v1: ArtifactRecord;
  v2: ArtifactRecord;
  annotations: ArtifactAnnotation[];
} {
  const annotations: ArtifactAnnotation[] = [];
  const base = {
    id: "art-plan",
    projectId: PROJECT_ID,
    chatId: CHAT_ID,
    turnId: "turn-1",
    title: "Execution Plan",
    kind: "markdown" as const,
    summary: "SQLite durable artifact pipeline",
    actionable: true,
    version: 2,
    unresolvedAnnotationCount: 0,
    resolvedAnnotationCount: 0,
    createdAt: 1000,
    updatedAt: 2000,
    filePath: null,
    versions: [
      { version: 2, title: "Execution Plan", summary: "v2", createdAt: 2000 },
      { version: 1, title: "Execution Plan", summary: "v1", createdAt: 1000 },
    ],
    unresolvedAnnotations: [],
    annotations: [],
  };
  const v1: ArtifactRecord = {
    ...base,
    content: "# Plan\n\nInitial step one.",
    requestedVersion: 1,
  };
  const v2: ArtifactRecord = {
    ...base,
    content:
      "# Plan\n\n> [!NOTE]\n> Keep Rust and SQLite as durable truth.\n\nReview the migration target carefully.",
    requestedVersion: 2,
  };
  return { v1, v2, annotations };
}

beforeEach(() => {
  tauriGlobals.__TAURI_INTERNALS__ = {};
  useChatArtifactsStore.setState({
    artifactsByChat: {},
    autoOpenArtifacts: true,
    preferencesLoaded: true,
  });
  useWorkbenchStore.setState(
    {
      ...initialWorkbench,
      project: {
        id: PROJECT_ID,
        name: "Sage",
        roots: [{ id: "root-1", name: "sage", path: "D:/Sage" }],
      } as never,
      projectTransitioning: false,
      activeTabId: CHAT_ID,
      tabs: [
        {
          id: CHAT_ID,
          kind: "chat",
          title: "Chat",
          position: 0,
          pinned: false,
          dirty: false,
        },
      ],
      chatUiById: {},
      activateTab: vi.fn(async () => undefined),
    },
    false,
  );
});

afterEach(() => {
  cleanup();
  delete tauriGlobals.__TAURI_INTERNALS__;
  useWorkbenchStore.setState(initialWorkbench, true);
  vi.clearAllMocks();
});

describe("ArtifactSurface Markdown & annotation review flow", () => {
  it("renders markdown alerts, saves highlight annotations to IPC, diffs versions, and submits review to chat", async () => {
    const db = makeRecordState();
    let seq = 0;

    invokeEdge.mockImplementation(async (command: string, args?: unknown) => {
      const req =
        (args as { request?: Record<string, unknown> })?.request ?? {};
      if (command === "read_chat_artifact") {
        const ver = typeof req.version === "number" ? req.version : 2;
        const unresolved = db.annotations.filter((a) => !a.resolved);
        const resolved = db.annotations.filter((a) => a.resolved);
        const src = ver === 1 ? db.v1 : db.v2;
        return {
          ...src,
          unresolvedAnnotationCount: unresolved.length,
          resolvedAnnotationCount: resolved.length,
          unresolvedAnnotations: unresolved,
          annotations: [...db.annotations],
        };
      }
      if (command === "create_artifact_annotation") {
        seq += 1;
        const created: ArtifactAnnotation = {
          id: `ann-${seq}`,
          projectId: PROJECT_ID,
          chatId: CHAT_ID,
          artifactId: db.v2.id,
          version: Number(req.version ?? 2),
          quote: String(req.quote ?? ""),
          anchor: String(req.anchor ?? ""),
          comment: String(req.comment ?? ""),
          resolved: false,
          createdAt: 3000 + seq,
          resolvedAt: null,
        };
        db.annotations.push(created);
        return created;
      }
      if (command === "resolve_artifact_annotation") {
        const hit = db.annotations.find((a) => a.id === req.annotationId);
        if (hit) hit.resolved = Boolean(req.resolved);
        return Boolean(hit);
      }
      if (command === "delete_artifact_annotation") {
        const idx = db.annotations.findIndex((a) => a.id === req.annotationId);
        if (idx >= 0) db.annotations.splice(idx, 1);
        return idx >= 0;
      }
      return null;
    });

    const { container } = render(
      <ArtifactSurface
        projectId={PROJECT_ID}
        chatId={CHAT_ID}
        artifactId="art-plan"
      />,
    );

    expect(
      await screen.findByRole("heading", { name: "Execution Plan" }),
    ).toBeVisible();
    expect(screen.getByLabelText("Note")).toBeVisible();
    const targetParagraph = screen.getByText(
      /Review the migration target carefully/i,
    );

    const textNode = targetParagraph.firstChild!;
    const range = document.createRange();
    range.setStart(textNode, 0);
    range.setEnd(textNode, "Review the migration target".length);
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);

    fireEvent.mouseUp(container.querySelector(".artifact-markdown__article")!);

    const commentBtn = await screen.findByRole("button", { name: "Comment" });
    fireEvent.click(commentBtn);

    const input = screen.getByRole("textbox", { name: "Annotation comment" });
    fireEvent.change(input, {
      target: { value: "Verify SQLite foreign keys first." },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save comment" }));

    await waitFor(() =>
      expect(invokeEdge).toHaveBeenCalledWith("create_artifact_annotation", {
        request: expect.objectContaining({
          artifactId: "art-plan",
          version: 2,
          quote: "Review the migration target",
          comment: "Verify SQLite foreign keys first.",
        }),
      }),
    );

    expect(
      await screen.findByText("Verify SQLite foreign keys first."),
    ).toBeVisible();
    expect(
      useWorkbenchStore.getState().chatUiById[CHAT_ID]?.attachedContext,
    ).toEqual([
      expect.objectContaining({
        kind: "artifactAnnotation",
        artifactId: "art-plan",
        annotationId: "ann-1",
        comment: "Verify SQLite foreign keys first.",
      }),
    ]);

    const form = document.createElement("form");
    form.className = "composer";
    const pane = document.createElement("div");
    pane.className = "agent-chat-pane";
    pane.dataset.chatId = CHAT_ID;
    const ta = document.createElement("textarea");
    ta.value = "";
    const unsubComposer = useWorkbenchStore.subscribe((state) => {
      ta.value = state.chatUiById[CHAT_ID]?.composerText ?? "";
    });
    form.appendChild(ta);
    const submitSpy = vi.fn();
    form.requestSubmit = submitSpy;
    pane.appendChild(form);
    document.body.appendChild(pane);

    const submitReviewButtons = screen.getAllByRole("button", {
      name: /Submit Review \(1\)/i,
    });
    fireEvent.click(submitReviewButtons[0]);
    await waitFor(() => expect(submitSpy).toHaveBeenCalledTimes(1));
    expect(
      useWorkbenchStore.getState().chatUiById[CHAT_ID]?.composerText,
    ).toContain("Execution Plan");
    unsubComposer();
    pane.remove();

    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    expect(
      await screen.findByRole("region", { name: "Changes from v1 to v2" }),
    ).toBeVisible();
    expect(screen.getByText(/Comparing v1 -> v2/)).toBeVisible();

    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    fireEvent.click(screen.getByRole("button", { name: "Resolve annotation" }));
    await waitFor(() =>
      expect(invokeEdge).toHaveBeenCalledWith("resolve_artifact_annotation", {
        request: expect.objectContaining({
          annotationId: "ann-1",
          resolved: true,
        }),
      }),
    );
    await waitFor(() =>
      expect(
        useWorkbenchStore.getState().chatUiById[CHAT_ID]?.attachedContext,
      ).toEqual([]),
    );
  });
});
