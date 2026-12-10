import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { EditorView } from "@codemirror/view";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useEditorCaretStore } from "./state/editorCaretStore";
import { useWorkbenchStore } from "../../app/store";
import type { WorkbenchTab } from "../../domain/chat";
import type { EditorDocument } from "../../domain/editor";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { contentText } from "./editor/editorContent";
import { purgeEditorStateCache } from "../../shared/state/settingWriteQueue";
import { FileSurface } from "./FileSurface";
import { MAX_EDITABLE_CONTENT_BYTES } from "./editor/editorContent";
// Preload the lazy modules, so a first open does not race its cold import
// against a one-second query.
import "./editor/CodeMirrorEditorRuntime";
import "./editor/FileFindBar";
import "./editor/fileSymbolNavigation";
import "../outline/syntaxOutline";
import "./editor/editorLanguageJavaScript";
import { tab as makeTab } from "../../test/__tests__/factories";

const path = "debounce.txt";
const resource = { rootId: "root-a", relativePath: path };
const version = { fingerprint: "base", byteLen: 5, modifiedAt: null };
const document: EditorDocument = {
  resource,
  disk: version,
  base: version,
  buffer: {
    fingerprint: "base",
    byteLen: 5,
    revision: 0,
    content: "base\n",
  },
  lineEnding: "lf",
  dirty: false,
  conflict: null,
};
const tab: WorkbenchTab = makeTab({
  id: `file:${path}`,
  title: path,
  position: 1,
  resource,
});
const initialState = useWorkbenchStore.getState();
const initialCaret = useEditorCaretStore.getState();
const editorPort = getWorkbenchPorts().editor;

function viewForEditor(editor: HTMLElement) {
  const view = EditorView.findFromDOM(editor);
  if (!view) {
    throw new Error("Expected a mounted CodeMirror editor");
  }
  return view;
}

function activeEditorText() {
  const editor = useWorkbenchStore.getState().activeEditor;
  return editor?.phase === "ready" ? contentText(editor.content) : null;
}

function replaceEditorContent(editor: HTMLElement, content: string) {
  const view = viewForEditor(editor);
  act(() => {
    view.dispatch({
      changes: { from: 0, to: view.state.doc.length, insert: content },
    });
  });
}

function editorSelection(editor: HTMLElement) {
  const selection = viewForEditor(editor).state.selection.main;
  return { start: selection.from, end: selection.to };
}

function setReadyEditor(
  nextTab: WorkbenchTab = tab,
  content = document.buffer.content,
) {
  const nextResource = nextTab.resource!;
  const nextDocument = {
    ...document,
    resource: nextResource,
    buffer: { ...document.buffer, content },
  };
  useWorkbenchStore.setState({
    tabs: [nextTab],
    activeTabId: nextTab.id,
    activeEditor: {
      phase: "ready",
      resource: nextResource,
      document: nextDocument,
      content,
      revision: 0,
      persistedRevision: 0,
      persisting: false,
      saving: false,
      message: null,
    },
  });
}

afterEach(() => {
  purgeEditorStateCache();
  useWorkbenchStore.setState(initialState, true);
  useEditorCaretStore.setState(initialCaret, true);
  vi.useRealTimers();
});

describe("FileSurface document language", () => {
  it("keeps one resource root across loading, error, and ready states", () => {
    useWorkbenchStore.setState({
      tabs: [tab],
      activeTabId: tab.id,
      activeEditor: { phase: "loading", resource },
      loadEditor: vi.fn(async () => undefined),
    });
    render(<FileSurface tab={tab} />);

    const fileRegion = () =>
      screen.getByRole("region", { name: `File editor ${path}` });
    expect(fileRegion()).toHaveClass("file-surface", "resource-document");
    expect(screen.getByRole("status")).toHaveTextContent(`Loading ${path}…`);

    act(() => {
      useWorkbenchStore.setState({
        activeEditor: {
          phase: "error",
          resource,
          message: "The file is unavailable.",
        },
      });
    });
    expect(fileRegion()).toHaveClass("file-surface", "resource-document");
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.getByRole("alert")).toHaveTextContent(
      `Could not open ${path}`,
    );
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(screen.getByRole("alert")).toHaveTextContent(
      "The file is unavailable.",
    );

    act(() => setReadyEditor());
    expect(fileRegion()).toHaveClass("file-surface", "resource-document");
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("FileSurface durability cadence", () => {
  it("keeps edit, keyboard save, undo, and conflict behavior at the File surface", async () => {
    const save = vi.fn(async () => true);
    setReadyEditor({ ...tab, dirty: true });
    useWorkbenchStore.setState((state) => ({
      saveActiveEditor: save,
      activeEditor:
        state.activeEditor?.phase === "ready"
          ? {
              ...state.activeEditor,
              document: {
                ...state.activeEditor.document,
                conflict: {
                  kind: "external-change",
                  message: "Disk content changed",
                },
              },
            }
          : state.activeEditor,
    }));
    render(<FileSurface tab={{ ...tab, dirty: true }} />);

    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });
    replaceEditorContent(editor, "edited\n");
    expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
      phase: "ready",
      revision: 1,
    });
    expect(activeEditorText()).toBe("edited\n");
    expect(
      await screen.findByText("This file changed outside Sage."),
    ).toBeVisible();
    expect(screen.queryByText("Disk content changed")).toBeNull();

    fireEvent.keyDown(
      screen.getByRole("region", { name: `File editor ${path}` }),
      { key: "s", ctrlKey: true },
    );
    expect(save).toHaveBeenCalledOnce();
    expect(screen.queryByRole("button", { name: "Discard" })).toBeNull();
  });

  it("keeps typing in the editor after a keyboard save", async () => {
    setReadyEditor({ ...tab, dirty: true });
    render(<FileSurface tab={{ ...tab, dirty: true }} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });
    const view = viewForEditor(editor);
    act(() => view.focus());
    const setSaving = (saving: boolean) =>
      act(() =>
        useWorkbenchStore.setState((state) => ({
          activeEditor:
            state.activeEditor?.phase === "ready"
              ? { ...state.activeEditor, saving }
              : state.activeEditor,
        })),
      );
    setSaving(true);
    expect(editor).toHaveAttribute("aria-readonly", "true");
    expect(editor).toHaveAttribute("contenteditable", "true");
    expect(view.hasFocus).toBe(true);
    setSaving(false);
    expect(editor).toHaveAttribute("aria-readonly", "false");
    expect(view.hasFocus).toBe(true);
  });

  it("says why an edit past the size limit was not applied", async () => {
    setReadyEditor();
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });
    const view = viewForEditor(editor);
    act(() => {
      view.dispatch({
        changes: {
          from: 0,
          insert: "x".repeat(MAX_EDITABLE_CONTENT_BYTES),
        },
      });
    });
    expect(view.state.doc.toString()).toBe("base\n");
    expect(await screen.findByRole("status")).toHaveTextContent(
      "That edit was not applied: it would make this file larger than 50 MiB",
    );
    act(() => {
      view.dispatch({ changes: { from: 0, insert: "y" } });
    });
    expect(screen.queryByText(/That edit was not applied/u)).toBeNull();
  });

  it("focuses the editor of a File that New File just opened", async () => {
    const { requestEditorFocus } =
      await import("../../shared/state/workbenchSlots");
    setReadyEditor();
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });
    expect(viewForEditor(editor).hasFocus).toBe(false);
    act(() =>
      requestEditorFocus({ rootId: "root-a", relativePath: "other.txt" }),
    );
    expect(viewForEditor(editor).hasFocus).toBe(false);
    act(() => requestEditorFocus({ ...resource }));
    await waitFor(() => expect(viewForEditor(editor).hasFocus).toBe(true));
  });

  it("takes a New File focus request made before its editor mounts", async () => {
    const { requestEditorFocus } =
      await import("../../shared/state/workbenchSlots");
    requestEditorFocus(resource);
    setReadyEditor();
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });
    await waitFor(() => expect(viewForEditor(editor).hasFocus).toBe(true));
  });

  it("clears the dirty marker when undo returns a clean file to disk content", async () => {
    setReadyEditor();
    render(<FileSurface tab={tab} />);

    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });
    replaceEditorContent(editor, "edited\n");
    expect(useWorkbenchStore.getState().tabs[0]?.dirty).toBe(true);

    fireEvent.keyDown(editor, { key: "z", ctrlKey: true });

    expect(activeEditorText()).toBe(document.buffer.content);
    expect(useWorkbenchStore.getState().tabs[0]?.dirty).toBe(false);
  });

  it("sends one trailing snapshot after 750 ms", async () => {
    vi.useFakeTimers();
    const snapshot = vi
      .spyOn(editorPort, "snapshotEditorBuffer")
      .mockResolvedValue({
        revision: 1,
        applied: true,
        persistedAt: 1,
        dirty: true,
      });
    useWorkbenchStore.setState({
      tabs: [tab],
      activeTabId: tab.id,
      activeEditor: {
        phase: "ready",
        resource,
        document,
        content: document.buffer.content,
        revision: 0,
        persistedRevision: 0,
        persisting: false,
        saving: false,
        message: null,
      },
    });
    render(<FileSurface tab={tab} />);

    act(() => {
      useWorkbenchStore.getState().updateEditorContent("edited\n");
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(749);
    });
    expect(snapshot).not.toHaveBeenCalled();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(snapshot).toHaveBeenCalledTimes(1);
    expect(snapshot).toHaveBeenCalledWith(
      expect.objectContaining({ resource, content: "edited\n", revision: 1 }),
    );
  });

  it("renders a file read-only when the host owns its review surface", async () => {
    // Evaluated up front, so an editing load would land before the check below.
    await import("./editor/editorEditing");
    setReadyEditor();
    render(<FileSurface tab={tab} readOnly />);

    const editor = await screen.findByRole("textbox", { name: `Edit ${path}` });
    expect(editor).toHaveAttribute("aria-readonly", "true");
    replaceEditorContent(editor, "must not be accepted");
    expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
      phase: "ready",
      content: document.buffer.content,
      revision: 0,
    });

    fireEvent.keyDown(editor, { key: "f", ctrlKey: true });
    expect(
      await screen.findByRole("textbox", { name: "Find text" }),
    ).toBeVisible();
    fireEvent.keyDown(editor, { key: "g", ctrlKey: true });
    expect(
      await screen.findByRole("textbox", { name: "Go to line" }),
    ).toBeVisible();
    fireEvent.keyDown(editor, { key: "s", ctrlKey: true });
    expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
      content: document.buffer.content,
      revision: 0,
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(
      editor.closest(".cm-editor")?.querySelector(".cm-foldGutter"),
    ).toBeNull();
  });

  it("gives an editable File its editing features within the same wait", async () => {
    await import("./editor/editorEditing");
    setReadyEditor();
    render(<FileSurface tab={tab} />);

    const editor = await screen.findByRole("textbox", { name: `Edit ${path}` });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(
      editor.closest(".cm-editor")?.querySelector(".cm-foldGutter"),
    ).not.toBeNull();
  });

  it("keeps a read-only File free of editing features during a Project transition", async () => {
    await import("./editor/editorEditing");
    setReadyEditor();
    useWorkbenchStore.setState({ projectTransitioning: true });
    render(<FileSurface tab={tab} readOnly />);

    const editor = await screen.findByRole("textbox", { name: `Edit ${path}` });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(
      editor.closest(".cm-editor")?.querySelector(".cm-foldGutter"),
    ).toBeNull();
  });

  it("freezes editor input while a Project transition owns the projection", async () => {
    setReadyEditor();
    useWorkbenchStore.setState({ projectTransitioning: true });
    render(<FileSurface tab={tab} />);

    expect(
      await screen.findByRole("textbox", { name: `Edit ${path}` }),
    ).toHaveAttribute("aria-readonly", "true");
    act(() => {
      useWorkbenchStore.getState().updateEditorContent("must not be accepted");
    });
    expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
      phase: "ready",
      content: document.buffer.content,
      revision: 0,
    });
  });

  it("isolates editor history and lifecycle by full Resource identity", async () => {
    const firstResource = {
      rootId: "root-a",
      relativePath: "src/shared.ts",
    };
    const firstTab = {
      ...tab,
      id: "file:root-a:src/shared.ts",
      title: "shared.ts",
      resource: firstResource,
    };
    setReadyEditor(firstTab, "first resource");
    const { rerender } = render(<FileSurface tab={firstTab} />);
    const firstEditor = await screen.findByRole("textbox", {
      name: "Edit src/shared.ts",
    });
    const firstView = viewForEditor(firstEditor);
    const destroy = vi.spyOn(firstView, "destroy");

    replaceEditorContent(firstEditor, "shared content");
    expect(firstView.state.doc.toString()).toBe("shared content");

    const secondResource = {
      rootId: "root-b",
      relativePath: "src/shared.ts",
    };
    const secondTab = {
      ...tab,
      id: "file:root-b:src/shared.ts",
      title: "shared.ts",
      resource: secondResource,
    };
    const firstState = firstView.state;
    act(() => {
      setReadyEditor(secondTab, "shared content");
      rerender(<FileSurface tab={secondTab} />);
    });

    // EditorStateCache reuses the mounted EditorView across tab switches while
    // swapping to a distinct EditorState keyed by full Resource identity.
    expect(destroy).not.toHaveBeenCalled();
    const secondEditor = await screen.findByRole("textbox", {
      name: "Edit src/shared.ts",
    });
    const secondView = viewForEditor(secondEditor);
    expect(secondView).toBe(firstView);
    expect(secondView.state).not.toBe(firstState);

    fireEvent.keyDown(secondEditor, { key: "z", ctrlKey: true });

    expect(secondView.state.doc.toString()).toBe("shared content");
    expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
      phase: "ready",
      resource: secondResource,
      content: "shared content",
      revision: 0,
    });
  });
});

describe("FileSurface location navigation", () => {
  it("places a collapsed caret at an exact Unicode-aware location", async () => {
    const content = "zero\n🙂 target";
    setReadyEditor(tab, content);
    useWorkbenchStore.setState({
      projectGeneration: 3,
      nativeTransitionEpoch: 7,
      fileNavigationTarget: {
        projectId: "project-a",
        projectGeneration: 3,
        transitionEpoch: 7,
        resource,
        lineNumber: 2,
        columnNumber: 3,
        selection: { kind: "caret" },
      },
    });
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });

    expect(editor).toHaveFocus();
    expect(editorSelection(editor)).toEqual({ start: 8, end: 8 });
    expect(useWorkbenchStore.getState().fileNavigationTarget).toBeNull();
  });

  it("selects the exact Unicode match range and clamps stale offsets", async () => {
    const content = "zero\n🙂 needle tail";
    setReadyEditor(tab, content);
    useWorkbenchStore.setState({
      projectGeneration: 3,
      nativeTransitionEpoch: 7,
      fileNavigationTarget: {
        projectId: "project-a",
        projectGeneration: 3,
        transitionEpoch: 7,
        resource,
        lineNumber: 2,
        columnNumber: 3,
        selection: {
          kind: "match",
          query: "needle",
          caseSensitive: true,
        },
      },
    });
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });

    expect(editor).toHaveFocus();
    expect(editorSelection(editor)).toEqual({ start: 8, end: 14 });
    expect(useWorkbenchStore.getState().fileNavigationTarget).toBeNull();

    act(() => {
      useWorkbenchStore.setState({
        fileNavigationTarget: {
          projectId: "project-a",
          projectGeneration: 3,
          transitionEpoch: 7,
          resource,
          lineNumber: 0xffff_ffff,
          columnNumber: 0xffff_ffff,
          selection: {
            kind: "match",
            query: "needle",
            caseSensitive: false,
          },
        },
      });
    });

    expect(editorSelection(editor)).toEqual({
      start: content.length,
      end: content.length,
    });
    expect(useWorkbenchStore.getState().fileNavigationTarget).toBeNull();
  });

  it("does not reveal a Search target during a transition or after its epoch retires", async () => {
    setReadyEditor(tab, "alpha needle omega");
    const target = {
      projectId: "project-a",
      projectGeneration: 3,
      transitionEpoch: 7,
      resource,
      lineNumber: 1,
      columnNumber: 7,
      selection: {
        kind: "match" as const,
        query: "needle",
        caseSensitive: true,
      },
    };
    useWorkbenchStore.setState({
      projectGeneration: 3,
      nativeTransitionEpoch: 7,
      projectTransitioning: true,
      fileNavigationTarget: target,
    });
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });

    expect(editorSelection(editor).start).toBe(0);
    expect(useWorkbenchStore.getState().fileNavigationTarget).toBe(target);

    act(() => {
      useWorkbenchStore.setState({
        nativeTransitionEpoch: 8,
        projectTransitioning: false,
      });
    });

    expect(editorSelection(editor).start).toBe(0);
    expect(useWorkbenchStore.getState().fileNavigationTarget).toBe(target);
  });

  it("never selects content beyond the bounded editor ceiling", async () => {
    const content = `${"a".repeat(MAX_EDITABLE_CONTENT_BYTES)}\nneedle`;
    setReadyEditor(tab, content);
    useWorkbenchStore.setState({
      fileNavigationTarget: {
        projectId: "project-a",
        projectGeneration: useWorkbenchStore.getState().projectGeneration,
        transitionEpoch: useWorkbenchStore.getState().nativeTransitionEpoch,
        resource,
        lineNumber: 1,
        columnNumber: 0xffff_ffff,
        selection: {
          kind: "match",
          query: "needle",
          caseSensitive: true,
        },
      },
    });
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });

    expect(editorSelection(editor)).toEqual({
      start: MAX_EDITABLE_CONTENT_BYTES,
      end: MAX_EDITABLE_CONTENT_BYTES,
    });
    expect(useWorkbenchStore.getState().fileNavigationTarget).toBeNull();
  });

  it("preserves an open Editor Find while revealing a Search match", async () => {
    setReadyEditor(tab, "alpha needle omega");
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });
    fireEvent.keyDown(editor, { key: "f", ctrlKey: true });
    const find = await screen.findByRole("textbox", { name: "Find text" });
    fireEvent.change(find, { target: { value: "alpha" } });

    act(() => {
      useWorkbenchStore.setState({
        fileNavigationTarget: {
          projectId: "project-a",
          projectGeneration: useWorkbenchStore.getState().projectGeneration,
          transitionEpoch: 0,
          resource,
          lineNumber: 1,
          columnNumber: 7,
          selection: {
            kind: "match",
            query: "needle",
            caseSensitive: true,
          },
        },
      });
    });

    expect(screen.getByRole("search", { name: "Find in file" })).toBeVisible();
    expect(find).toHaveValue("alpha");
    expect(editor).toHaveFocus();
    expect(editorSelection(editor)).toEqual({ start: 6, end: 12 });
  });
});

describe("FileSurface in-file find", () => {
  it("navigates literal matches with wrap, case control, and editor focus recovery", async () => {
    setReadyEditor(tab, "Needle needle needle");
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });

    editor.focus();
    fireEvent.keyDown(editor, { key: "f", ctrlKey: true, shiftKey: true });
    expect(screen.queryByRole("search", { name: "Find in file" })).toBeNull();
    expect(editor).toHaveFocus();

    fireEvent.keyDown(editor, { key: "f", ctrlKey: true });
    const query = await screen.findByRole("textbox", { name: "Find text" });
    expect(screen.getByRole("search", { name: "Find in file" })).toHaveClass(
      "editor-find--overlay",
    );
    expect(screen.getByRole("textbox", { name: `Edit ${path}` })).toBe(editor);
    expect(query).toHaveFocus();
    fireEvent.change(query, { target: { value: "" } });
    expect(screen.getByRole("status")).toHaveTextContent("No query");

    fireEvent.change(query, { target: { value: "needle" } });
    expect(screen.getByRole("status")).toHaveTextContent("1 of 3 matches");
    expect(editorSelection(editor)).toEqual({ start: 0, end: 6 });

    fireEvent.click(screen.getByRole("button", { name: "Previous match" }));
    expect(screen.getByRole("status")).toHaveTextContent("3 of 3 matches");
    expect(editorSelection(editor).start).toBe(14);

    fireEvent.click(screen.getByRole("button", { name: "Next match" }));
    expect(screen.getByRole("status")).toHaveTextContent("1 of 3 matches");
    expect(editorSelection(editor).start).toBe(0);

    fireEvent.keyDown(query, { key: "Enter", shiftKey: true });
    expect(screen.getByRole("status")).toHaveTextContent("3 of 3 matches");
    expect(editorSelection(editor).start).toBe(14);

    fireEvent.keyDown(query, { key: "Enter" });
    expect(screen.getByRole("status")).toHaveTextContent("1 of 3 matches");
    expect(editorSelection(editor).start).toBe(0);

    fireEvent.click(screen.getByRole("button", { name: "Match case" }));
    expect(screen.getByRole("button", { name: "Match case" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(screen.getByRole("status")).toHaveTextContent("1 of 2 matches");
    expect(editorSelection(editor).start).toBe(7);

    fireEvent.change(query, { target: { value: "absent" } });
    expect(screen.getByRole("status")).toHaveTextContent("No matches");
    expect(editorSelection(editor)).toEqual({ start: 7, end: 7 });

    fireEvent.keyDown(query, { key: "Escape" });
    expect(screen.queryByRole("search", { name: "Find in file" })).toBeNull();
    expect(screen.getByRole("textbox", { name: `Edit ${path}` })).toBe(editor);
    expect(editor).toHaveFocus();
  });

  it("reports no match and saves while Find owns focus", async () => {
    const save = vi.fn(async () => true);
    setReadyEditor();
    useWorkbenchStore.setState({ saveActiveEditor: save });
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });

    fireEvent.keyDown(editor, { key: "f", ctrlKey: true });
    const query = await screen.findByRole("textbox", { name: "Find text" });
    expect(query).toHaveFocus();
    fireEvent.change(query, {
      target: { value: "absent" },
    });
    expect(screen.getByRole("status")).toHaveTextContent("No matches");

    fireEvent.keyDown(query, { key: "s", ctrlKey: true });
    expect(save).toHaveBeenCalledOnce();
  });

  it("fails closed when content exceeds the editor ceiling", async () => {
    setReadyEditor(tab, "a".repeat(MAX_EDITABLE_CONTENT_BYTES + 1));
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });

    expect(editor).toHaveAttribute(
      "data-max-content-bytes",
      String(MAX_EDITABLE_CONTENT_BYTES),
    );
    fireEvent.keyDown(editor, { key: "f", ctrlKey: true });
    fireEvent.change(
      await screen.findByRole("textbox", { name: "Find text" }),
      { target: { value: "a" } },
    );

    expect(screen.getByRole("status")).toHaveTextContent(
      "File exceeds the 50 MiB Find limit",
    );
    expect(
      screen.getByRole("button", { name: "Previous match" }),
    ).toBeDisabled();
    expect(screen.getByRole("button", { name: "Next match" })).toBeDisabled();
  });

  it("recomputes results for content changes and retires the index for a new resource", async () => {
    setReadyEditor(tab, "alpha alpha");
    const { rerender } = render(<FileSurface tab={tab} />);
    let editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });

    fireEvent.keyDown(editor, { key: "f", ctrlKey: true });
    const query = await screen.findByRole("textbox", { name: "Find text" });
    fireEvent.change(query, { target: { value: "alpha" } });
    fireEvent.keyDown(query, { key: "Enter" });
    expect(screen.getByRole("status")).toHaveTextContent("2 of 2 matches");

    replaceEditorContent(editor, "alpha");
    expect(screen.getByRole("status")).toHaveTextContent("2 of 2 matches");
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent("1 of 1 match"),
    );

    const nextResource = { rootId: "root-b", relativePath: "next.txt" };
    const nextTab = {
      ...tab,
      id: "file:next.txt",
      title: "next.txt",
      resource: nextResource,
    };
    act(() => setReadyEditor(nextTab, "alpha z alpha"));
    rerender(<FileSurface tab={nextTab} />);
    editor = await screen.findByRole("textbox", { name: "Edit next.txt" });

    expect(screen.getByRole("status")).toHaveTextContent("1 of 2 matches");
    expect(editorSelection(editor)).toEqual({ start: 0, end: 5 });
  });
});
