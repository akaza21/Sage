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
  v3: ArtifactRecord | null;
  html: ArtifactRecord;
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
  const html: ArtifactRecord = {
    ...base,
    id: "art-html",
    title: "Widget Preview",
    kind: "html",
    actionable: false,
    content: "<h1>Hello Widget</h1>\n<p>Live UI</p>",
    requestedVersion: 2,
  };
  return { v1, v2, v3: null, html, annotations };
}

function installArtifactInvoke(db: ReturnType<typeof makeRecordState>) {
  let seq = 0;
  invokeEdge.mockImplementation(async (command: string, args?: unknown) => {
    const req = (args as { request?: Record<string, unknown> })?.request ?? {};
    if (command === "read_chat_artifact") {
      if (req.artifactId === db.html.id) return db.html;
      const latest = db.v3 ?? db.v2;
      const ver =
        typeof req.version === "number" ? req.version : latest.version;
      const unresolved = db.annotations.filter((a) => !a.resolved);
      const resolved = db.annotations.filter((a) => a.resolved);
      const src = ver === 1 ? db.v1 : ver === 2 ? db.v2 : latest;
      return {
        ...src,
        version: latest.version,
        versions: latest.versions,
        unresolvedAnnotationCount: unresolved.length,
        resolvedAnnotationCount: resolved.length,
        unresolvedAnnotations: unresolved,
        annotations: [...db.annotations],
      };
    }
    if (command === "update_chat_artifact") {
      const nextContent = String(req.content ?? "");
      db.v3 = {
        ...db.v2,
        content: nextContent,
        version: 3,
        requestedVersion: 3,
        updatedAt: 3000,
        versions: [
          {
            version: 3,
            title: db.v2.title,
            summary: db.v2.summary,
            createdAt: 3000,
          },
          ...db.v2.versions,
        ],
      };
      return db.v3;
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
}

function selectParagraphRange(container: HTMLElement, text: string) {
  const targetParagraph = screen.getByText(new RegExp(text, "i"));
  const textNode = targetParagraph.firstChild!;
  const range = document.createRange();
  range.setStart(textNode, 0);
  range.setEnd(textNode, text.length);
  const selection = window.getSelection()!;
  selection.removeAllRanges();
  selection.addRange(range);
  fireEvent.mouseUp(container.querySelector(".artifact-markdown__article")!);
}

function mountComposerSpy(chatId: string) {
  const form = document.createElement("form");
  form.className = "composer";
  const pane = document.createElement("div");
  pane.className = "agent-chat-pane";
  pane.dataset.chatId = chatId;
  const ta = document.createElement("textarea");
  ta.value = "";
  const unsub = useWorkbenchStore.subscribe((state) => {
    ta.value = state.chatUiById[chatId]?.composerText ?? "";
  });
  form.appendChild(ta);
  const submitSpy = vi.fn();
  form.requestSubmit = submitSpy;
  pane.appendChild(form);
  document.body.appendChild(pane);
  return {
    submitSpy,
    dispose: () => {
      unsub();
      pane.remove();
    },
  };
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
    installArtifactInvoke(db);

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
    selectParagraphRange(container, "Review the migration target");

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

    const composer = mountComposerSpy(CHAT_ID);

    const submitReviewButtons = screen.getAllByRole("button", {
      name: /Submit Review \(1\)/i,
    });
    fireEvent.click(submitReviewButtons[0]);
    await waitFor(() => expect(composer.submitSpy).toHaveBeenCalledTimes(1));
    expect(
      useWorkbenchStore.getState().chatUiById[CHAT_ID]?.composerText,
    ).toContain("Execution Plan");
    composer.dispose();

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

  it("toggles Preview and Code modes for Markdown and HTML artifacts", async () => {
    const db = makeRecordState();
    installArtifactInvoke(db);

    const view = render(
      <ArtifactSurface
        projectId={PROJECT_ID}
        chatId={CHAT_ID}
        artifactId="art-plan"
      />,
    );
    expect(
      await screen.findByRole("heading", { name: "Execution Plan" }),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "Preview" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(
      screen.getByRole("button", { name: "Download artifact" }),
    ).toHaveTextContent("Download");

    fireEvent.click(screen.getByRole("button", { name: "Code" }));
    const mdCode = screen.getByLabelText("Artifact source code");
    expect(mdCode).toHaveTextContent("# Plan");
    expect(screen.getByText("6 lines")).toBeVisible();

    fireEvent.click(screen.getByRole("button", { name: "Preview" }));
    expect(screen.getByLabelText("Note")).toBeVisible();

    view.rerender(
      <ArtifactSurface
        projectId={PROJECT_ID}
        chatId={CHAT_ID}
        artifactId="art-html"
      />,
    );
    expect(await screen.findByTitle("Widget Preview")).toBeVisible();
    expect(screen.queryByRole("button", { name: "Edit" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Code" }));
    const htmlCode = screen.getByLabelText("Artifact source code");
    expect(htmlCode).toHaveTextContent("<h1>Hello Widget</h1>");
    expect(screen.getByText("2 lines")).toBeVisible();
  });

  it("edits Markdown inline with dirty state, cancel discard, validation, and version-bumping save", async () => {
    const db = makeRecordState();
    installArtifactInvoke(db);

    render(
      <ArtifactSurface
        projectId={PROJECT_ID}
        chatId={CHAT_ID}
        artifactId="art-plan"
      />,
    );
    expect(
      await screen.findByRole("heading", { name: "Execution Plan" }),
    ).toBeVisible();

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(
      screen.getByRole("form", { name: "Edit Markdown artifact" }),
    ).toBeVisible();
    expect(screen.getByText("Up to date")).toBeVisible();
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();

    const editor = screen.getByRole("textbox", {
      name: "Edit artifact Markdown",
    });
    fireEvent.change(editor, { target: { value: "   " } });
    expect(screen.getByText("Unsaved changes")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(screen.getByText("Artifact content cannot be empty.")).toBeVisible();

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.getByLabelText("Note")).toBeVisible();
    expect(invokeEdge).not.toHaveBeenCalledWith(
      "update_chat_artifact",
      expect.anything(),
    );

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(
      screen.getByRole("textbox", { name: "Edit artifact Markdown" }),
      { target: { value: "# Updated Plan\n\nInline canvas edit saved." } },
    );
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(invokeEdge).toHaveBeenCalledWith("update_chat_artifact", {
        request: {
          projectId: PROJECT_ID,
          chatId: CHAT_ID,
          artifactId: "art-plan",
          content: "# Updated Plan\n\nInline canvas edit saved.",
        },
      }),
    );

    expect(await screen.findByText("Inline canvas edit saved.")).toBeVisible();
    expect(
      screen.getByRole("option", { name: "v3 (latest)" }),
    ).toBeInTheDocument();
  });

  it("submits selection quick actions (preset and Ask AI) to active chat", async () => {
    const db = makeRecordState();
    installArtifactInvoke(db);
    const composer = mountComposerSpy(CHAT_ID);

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

    selectParagraphRange(container, "Review the migration target");
    const bar = await screen.findByRole("group", {
      name: "Selection quick actions",
    });
    for (const label of [
      "Polish",
      "Shorter",
      "Longer",
      "Explain",
      "Ask AI",
      "Comment",
    ]) {
      expect(bar).toHaveTextContent(label);
    }

    fireEvent.click(screen.getByRole("button", { name: "Polish" }));
    await waitFor(() => expect(composer.submitSpy).toHaveBeenCalledTimes(1));
    expect(
      useWorkbenchStore.getState().chatUiById[CHAT_ID]?.composerText,
    ).toContain("Polish and clarify");

    useWorkbenchStore.setState((s) => ({
      chatUiById: {
        ...s.chatUiById,
        [CHAT_ID]: { ...s.chatUiById[CHAT_ID]!, composerText: "" },
      },
    }));
    selectParagraphRange(container, "Review the migration target");
    fireEvent.click(await screen.findByRole("button", { name: "Ask AI" }));
    fireEvent.change(
      screen.getByRole("textbox", { name: "Ask AI instruction" }),
      { target: { value: "Summarize into bullet points" } },
    );
    fireEvent.click(screen.getByRole("button", { name: "Send to chat" }));

    await waitFor(() => expect(composer.submitSpy).toHaveBeenCalledTimes(2));
    expect(
      useWorkbenchStore.getState().chatUiById[CHAT_ID]?.composerText,
    ).toContain("Summarize into bullet points");
    composer.dispose();
  });
});
