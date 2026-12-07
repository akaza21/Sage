import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { undo } from "@codemirror/commands";
import { EditorView } from "@codemirror/view";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useEditorCaretStore } from "../../app/editor/editorCaretStore";
import { useWorkbenchStore } from "../../app/store";
import type { WorkbenchTab } from "../../domain/chat";
import type { EditorDocument } from "../../domain/editor";
import { FIND_BAR_BINDINGS } from "../../domain/editorKeymapBindings";
import { settleLazyModules } from "../../test/settleLazyModules";
import { contentText } from "./editor/editorContent";
import { FileSurface } from "./FileSurface";
import { findMatches, type FindRequest } from "./editor/inFileFind";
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
  useWorkbenchStore.setState(initialState, true);
  useEditorCaretStore.setState(initialCaret, true);
  vi.useRealTimers();
});

/** jsdom has no Worker; this one answers on the next microtask. */
class InlineFindWorker {
  onmessage: ((event: MessageEvent) => void) | null = null;
  postMessage(request: FindRequest) {
    queueMicrotask(() =>
      this.onmessage?.({ data: findMatches(request) } as MessageEvent),
    );
  }
  terminate() {}
}

async function openFindBar(
  editor: HTMLElement,
  chord: { key: string; ctrlKey?: boolean; metaKey?: boolean } = {
    key: "f",
    ctrlKey: true,
  },
) {
  fireEvent.keyDown(editor, chord);
  // By label: a role query works out every control's name and visibility
  // through jsdom's style cascade. The Replace test checks their roles.
  const query = await screen.findByLabelText("Find text");
  fireEvent.change(query, { target: { value: "" } });
  for (const name of [
    "Match case",
    "Match whole word",
    "Use regular expression",
  ]) {
    const toggle = screen.getByLabelText(name);
    if (toggle.getAttribute("aria-pressed") === "true") fireEvent.click(toggle);
  }
  return query;
}

describe("FileSurface Find and Replace", () => {
  it("replaces one match, then all, and one undo reverses Replace all", async () => {
    setReadyEditor(tab, "cat cat cat");
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", { name: `Edit ${path}` });
    const view = viewForEditor(editor);

    fireEvent.keyDown(await openFindBar(editor), { key: "Escape" });
    fireEvent.keyDown(editor, { key: "h", ctrlKey: true });
    await screen.findByRole("textbox", { name: "Replace text" });
    const query = screen.getByRole("textbox", { name: "Find text" });
    expect(query).toHaveFocus();
    expect(
      screen.getByRole("button", { name: "Toggle Replace" }),
    ).toHaveAttribute("aria-expanded", "true");
    fireEvent.change(query, { target: { value: "cat" } });
    fireEvent.keyDown(query, { key: "Escape" });
    fireEvent.keyDown(editor, { key: "h", ctrlKey: true });
    await waitFor(() =>
      expect(
        screen.getByRole("textbox", { name: "Replace text" }),
      ).toHaveFocus(),
    );
    fireEvent.change(screen.getByRole("textbox", { name: "Replace text" }), {
      target: { value: "dog" },
    });
    expect(screen.getByRole("status")).toHaveTextContent("1 of 3 matches");

    await act(async () => {
      fireEvent.keyDown(screen.getByRole("textbox", { name: "Replace text" }), {
        key: "Enter",
      });
    });
    expect(activeEditorText()).toBe("dog cat cat");
    expect(screen.getByRole("status")).toHaveTextContent("1 of 2 matches");
    expect(editorSelection(editor)).toEqual({ start: 4, end: 7 });

    act(() => {
      view.dispatch({
        changes: { from: 11, insert: "!" },
        userEvent: "input.type",
      });
    });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Replace all" }));
    });
    expect(activeEditorText()).toBe("dog dog dog!");
    expect(screen.getByRole("status")).toHaveTextContent("No matches");
    const marks = () => editor.querySelectorAll(".cm-findMatch").length;
    expect(marks()).toBe(0);
    // Undo searches again after the typing pause; step over it.
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    act(() => {
      view.dispatch({
        changes: { from: 11, insert: "?" },
        userEvent: "input.type",
      });
    });

    act(() => {
      undo(view);
    });
    expect(activeEditorText()).toBe("dog dog dog!");
    act(() => {
      undo(view);
    });
    expect(activeEditorText()).toBe("dog cat cat!");
    await act(() => vi.runOnlyPendingTimersAsync());
    expect(screen.getByRole("status")).toHaveTextContent("1 of 2 matches");
    expect(marks()).toBe(2);
  });

  it("only selects the next match when Replace finds no match selected", async () => {
    setReadyEditor(tab, "cat cat");
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", { name: `Edit ${path}` });
    const query = await openFindBar(editor);
    fireEvent.change(query, { target: { value: "cat" } });
    fireEvent.click(screen.getByRole("button", { name: "Toggle Replace" }));
    const replacement = screen.getByRole("textbox", { name: "Replace text" });
    fireEvent.change(replacement, { target: { value: "dog" } });
    act(() => {
      viewForEditor(editor).dispatch({ selection: { anchor: 2 } });
    });

    await act(async () => {
      fireEvent.keyDown(replacement, { key: "Enter" });
    });
    expect(activeEditorText()).toBe("cat cat");
    expect(editorSelection(editor)).toEqual({ start: 4, end: 7 });
    await act(async () => {
      fireEvent.keyDown(replacement, { key: "Enter" });
    });
    expect(activeEditorText()).toBe("cat dog");
  });

  it("selects the next match after a longer replacement", async () => {
    setReadyEditor(tab, "foo foo foo");
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByLabelText(`Edit ${path}`);
    const query = await openFindBar(editor);
    fireEvent.change(query, { target: { value: "foo" } });
    fireEvent.click(screen.getByLabelText("Toggle Replace"));
    fireEvent.change(screen.getByLabelText("Replace text"), {
      target: { value: "barbaz" },
    });
    const replaceOne = async () =>
      act(async () => {
        fireEvent.keyDown(screen.getByLabelText("Replace text"), {
          key: "Enter",
        });
      });
    await replaceOne();
    expect(activeEditorText()).toBe("barbaz foo foo");
    expect(editorSelection(editor)).toEqual({ start: 7, end: 10 });
    await replaceOne();
    expect(activeEditorText()).toBe("barbaz barbaz foo");
  });

  it("replaces past the match cap", async () => {
    setReadyEditor(tab, "a ".repeat(12_000));
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByLabelText(`Edit ${path}`);
    const query = await openFindBar(editor);
    fireEvent.change(query, { target: { value: "a" } });
    expect(screen.getByRole("status")).toHaveTextContent("1 of 10000+ matches");
    const drawn = editor.querySelectorAll(".cm-findMatch").length;
    expect(drawn).toBeGreaterThan(0);
    expect(drawn).toBeLessThan(10_000);
    fireEvent.click(screen.getByLabelText("Toggle Replace"));
    fireEvent.change(screen.getByLabelText("Replace text"), {
      target: { value: "b" },
    });
    await act(async () => {
      fireEvent.click(screen.getByLabelText("Replace all"));
    });
    expect(activeEditorText()).toBe("b ".repeat(12_000));
  });

  it("searches a large File in the worker", async () => {
    const spawned = vi.fn();
    vi.stubGlobal(
      "Worker",
      class extends InlineFindWorker {
        constructor() {
          super();
          spawned();
        }
      },
    );
    try {
      setReadyEditor(tab, `${"x".repeat(70_000)} needle needle`);
      render(<FileSurface tab={tab} />);
      const editor = await screen.findByRole("textbox", {
        name: `Edit ${path}`,
      });
      const query = await openFindBar(editor);
      fireEvent.change(query, { target: { value: "needle" } });
      await waitFor(() =>
        expect(screen.getByRole("status")).toHaveTextContent("1 of 2 matches"),
      );
      expect(spawned).toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("replaces with pattern groups in the worker and reports a bad pattern", async () => {
    vi.stubGlobal("Worker", InlineFindWorker);
    try {
      setReadyEditor(tab, "a=1\nb=2");
      render(<FileSurface tab={tab} />);
      const editor = await screen.findByRole("textbox", {
        name: `Edit ${path}`,
      });
      const query = await openFindBar(editor);
      fireEvent.click(
        screen.getByRole("button", { name: "Use regular expression" }),
      );
      fireEvent.change(query, { target: { value: "^(\\w)=(\\d)$" } });
      await waitFor(() =>
        expect(screen.getByRole("status")).toHaveTextContent("1 of 2 matches"),
      );

      fireEvent.click(screen.getByRole("button", { name: "Toggle Replace" }));
      fireEvent.change(screen.getByRole("textbox", { name: "Replace text" }), {
        target: { value: "$2:$1" },
      });
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "Replace all" }));
      });
      expect(activeEditorText()).toBe("1:a\n2:b");

      fireEvent.change(query, { target: { value: "(?i:a)" } });
      await waitFor(() =>
        expect(screen.getByRole("status")).toHaveTextContent(
          "Use Match case, not an inline flag",
        ),
      );
      expect(screen.getByRole("status")).not.toHaveTextContent("(?i:a)");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("seeds the query from a one-line selection and leaves the caret alone while typing", async () => {
    setReadyEditor(tab, "alpha beta alpha\nbeta");
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", { name: `Edit ${path}` });
    const view = viewForEditor(editor);
    fireEvent.keyDown(await openFindBar(editor), { key: "Escape" });
    act(() => {
      view.dispatch({ selection: { anchor: 6, head: 10 } });
    });

    fireEvent.keyDown(editor, { key: "f", ctrlKey: true });
    const query = await screen.findByRole("textbox", { name: "Find text" });
    expect(query).toHaveValue("beta");
    expect(screen.getByRole("status")).toHaveTextContent("1 of 2 matches");
    expect(editorSelection(editor)).toEqual({ start: 6, end: 10 });

    editor.focus();
    act(() => {
      view.dispatch({ selection: { anchor: 0 } });
      view.dispatch(view.state.replaceSelection("x"));
    });
    expect(screen.getByRole("status")).toHaveTextContent("1 of 2 matches");
    expect(editorSelection(editor)).toEqual({ start: 1, end: 1 });

    fireEvent.keyDown(editor, { key: "F3" });
    expect(screen.getByRole("status")).toHaveTextContent("1 of 2 matches");
    expect(editorSelection(editor)).toEqual({ start: 7, end: 11 });
    fireEvent.keyDown(editor, { key: "F3" });
    expect(screen.getByRole("status")).toHaveTextContent("2 of 2 matches");
    expect(editorSelection(editor)).toEqual({ start: 18, end: 22 });
    fireEvent.keyDown(editor, { key: "F3" });
    expect(editorSelection(editor)).toEqual({ start: 7, end: 11 });
    act(() => {
      view.dispatch({ selection: { anchor: 14 } });
    });
    fireEvent.keyDown(editor, { key: "F3", shiftKey: true });
    expect(editorSelection(editor)).toEqual({ start: 7, end: 11 });
    fireEvent.keyDown(editor, { key: "F3", shiftKey: true });
    expect(editorSelection(editor)).toEqual({ start: 18, end: 22 });
  });

  it("answers exactly the find bar chords the Keyboard settings page lists", async () => {
    for (const apple of [false, true]) {
      vi.spyOn(navigator, "platform", "get").mockReturnValue(
        apple ? "MacIntel" : "Win32",
      );
      setReadyEditor(tab, "Cat cat cat");
      const { unmount } = render(<FileSurface tab={tab} />);
      const editor = await screen.findByRole("textbox", {
        name: `Edit ${path}`,
      });
      const query = await openFindBar(editor, {
        key: "f",
        [apple ? "metaKey" : "ctrlKey"]: true,
      });
      fireEvent.change(query, { target: { value: "cat" } });
      for (const binding of FIND_BAR_BINDINGS) {
        const chord = { ...binding, ...(apple ? binding.apple : undefined) };
        const primary = apple ? "metaKey" : "ctrlKey";
        const event = {
          // Option turns letters into other characters on macOS.
          key: chord.key === "enter" ? "Enter" : apple ? "ç" : chord.key,
          code:
            chord.key === "enter" ? "Enter" : `Key${chord.key.toUpperCase()}`,
          altKey: chord.alt === "required",
          [primary]: chord.ctrlOrMeta === "required",
        };
        if (binding.id === "find.replaceAll") {
          fireEvent.click(
            screen.getByRole("button", { name: "Toggle Replace" }),
          );
          const replacement = screen.getByRole("textbox", {
            name: "Replace text",
          });
          fireEvent.change(replacement, { target: { value: "x" } });
          await act(async () => {
            fireEvent.keyDown(replacement, { ...event, shiftKey: true });
          });
          expect(activeEditorText(), `${binding.id} with Shift`).toBe(
            "x cat cat",
          );
          fireEvent.change(replacement, { target: { value: "y" } });
          await act(async () => {
            fireEvent.keyDown(replacement, event);
          });
          expect(activeEditorText(), binding.id).toBe("x y y");
          continue;
        }
        const toggle = screen.getByRole("button", { name: binding.label });
        const before = toggle.getAttribute("aria-pressed");
        fireEvent.keyDown(query, { ...event, shiftKey: true });
        expect(toggle, `${binding.id} with Shift`).toHaveAttribute(
          "aria-pressed",
          before,
        );
        fireEvent.keyDown(query, event);
        expect(toggle, binding.id).not.toHaveAttribute("aria-pressed", before);
        fireEvent.click(toggle);
      }
      unmount();
    }
  });

  it("toggles options from the keyboard and keeps Replace off in a read-only File", async () => {
    setReadyEditor(tab, "Cat cat");
    render(<FileSurface tab={tab} readOnly />);
    const editor = await screen.findByRole("textbox", { name: `Edit ${path}` });
    const query = await openFindBar(editor);
    fireEvent.change(query, { target: { value: "cat" } });
    expect(screen.getByRole("status")).toHaveTextContent("1 of 2 matches");

    fireEvent.keyDown(query, { key: "c", code: "KeyC", altKey: true });
    expect(screen.getByRole("button", { name: "Match case" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(screen.getByRole("status")).toHaveTextContent("1 of 1 match");

    fireEvent.click(screen.getByRole("button", { name: "Toggle Replace" }));
    expect(
      screen.getByRole("textbox", { name: "Replace text" }),
    ).toBeDisabled();
    expect(screen.getByRole("button", { name: "Replace all" })).toBeDisabled();
    expect(activeEditorText()).toBe("Cat cat");
    fireEvent.keyDown(query, { key: "Escape" });
    fireEvent.keyDown(editor, { key: "h", ctrlKey: true });
    await waitFor(() =>
      expect(screen.getByRole("textbox", { name: "Find text" })).toHaveFocus(),
    );
  });
});

describe("FileSurface caret status", () => {
  it("keeps Ln and Col while typing at the end of the File", async () => {
    setReadyEditor(tab, "one\ntwo");
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });
    const view = viewForEditor(editor);
    act(() => {
      view.dispatch({ selection: { anchor: 7 } });
      view.dispatch(view.state.replaceSelection("!"));
    });
    expect(useEditorCaretStore.getState().caret).toEqual({
      line: 2,
      column: 5,
    });
  });
});

describe("FileSurface Go-to Line", () => {
  it("jumps the caret from Ctrl+G and keeps Find mutually exclusive", async () => {
    setReadyEditor(tab, "one\ntwo\nthree");
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });

    fireEvent.keyDown(editor, { key: "g", ctrlKey: true });
    const input = await screen.findByRole("textbox", { name: "Go to line" });
    expect(input).toHaveFocus();
    expect(screen.getByRole("search", { name: "Go to line" })).toBeVisible();

    fireEvent.change(input, { target: { value: "2:2" } });
    fireEvent.keyDown(input, { key: "Enter" });
    // JSDOM does not perform the browser's implicit form submission on Enter.
    fireEvent.submit(input.closest("form")!);
    expect(editorSelection(editor)).toEqual({ start: 5, end: 5 });
    expect(useEditorCaretStore.getState().caret).toEqual({
      line: 2,
      column: 2,
    });
    expect(editor).toHaveFocus();
    expect(screen.queryByRole("search", { name: "Go to line" })).toBeNull();

    fireEvent.keyDown(editor, { key: "f", ctrlKey: true });
    expect(screen.getByRole("search", { name: "Find in file" })).toBeVisible();
    fireEvent.keyDown(editor, { key: "g", ctrlKey: true });
    expect(screen.queryByRole("search", { name: "Find in file" })).toBeNull();
    expect(screen.getByRole("search", { name: "Go to line" })).toBeVisible();
    expect(screen.getByRole("textbox", { name: "Go to line" })).toHaveValue(
      "2:2",
    );

    fireEvent.keyDown(screen.getByLabelText(`File editor ${path}`), {
      key: "Escape",
    });
    expect(screen.queryByRole("search", { name: "Go to line" })).toBeNull();
    expect(editor).toHaveFocus();
  });

  it("rejects junk without moving the caret and stays closed in Preview", async () => {
    const markdownTab: WorkbenchTab = {
      ...tab,
      id: "file:docs/notes.md",
      title: "notes.md",
      resource: { rootId: "root-a", relativePath: "docs/notes.md" },
    };
    setReadyEditor(tab, "alpha\nbeta");
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });
    fireEvent.keyDown(editor, { key: "g", ctrlKey: true });
    const input = await screen.findByRole("textbox", { name: "Go to line" });
    fireEvent.change(input, { target: { value: "nope" } });
    fireEvent.keyDown(input, { key: "Enter" });
    // JSDOM does not perform the browser's implicit form submission on Enter.
    fireEvent.submit(input.closest("form")!);
    expect(screen.getByRole("status")).toHaveTextContent("Enter a line");
    expect(editorSelection(editor)).toEqual({ start: 0, end: 0 });
    expect(screen.getByRole("search", { name: "Go to line" })).toBeVisible();

    cleanup();
    setReadyEditor(markdownTab, "# Title\n\nHello");
    render(<FileSurface tab={markdownTab} />);
    await screen.findByRole("textbox", { name: "Edit docs/notes.md" });
    fireEvent.click(screen.getByRole("button", { name: "Preview file" }));
    fireEvent.keyDown(screen.getByLabelText("File editor docs/notes.md"), {
      key: "g",
      ctrlKey: true,
    });
    expect(screen.queryByRole("search", { name: "Go to line" })).toBeNull();
  });

  it("focuses and selects Go to line once on mount without re-selecting on each keystroke", async () => {
    setReadyEditor(tab, "alpha\nbeta\ngamma\ndelta");
    render(<FileSurface tab={tab} />);
    const editor = await screen.findByRole("textbox", {
      name: `Edit ${path}`,
    });
    fireEvent.keyDown(editor, { key: "g", ctrlKey: true });
    const input = (await screen.findByRole("textbox", {
      name: "Go to line",
    })) as HTMLInputElement;
    const selectSpy = vi.spyOn(input, "select");
    fireEvent.change(input, { target: { value: "1" } });
    fireEvent.change(input, { target: { value: "12" } });
    expect(input).toHaveValue("12");
    expect(selectSpy).not.toHaveBeenCalled();
  });
});

describe("FileSurface local symbol navigation", () => {
  const sourceTab: WorkbenchTab = {
    ...tab,
    id: "file:src/example.ts",
    title: "example.ts",
    resource: { rootId: "root-a", relativePath: "src/example.ts" },
  };

  it("moves the F12 caret to the declaration from the File's syntax Outline", async () => {
    const content =
      "const value = example();\n\nexport function example() {}\n";
    setReadyEditor(sourceTab, content);
    render(<FileSurface tab={sourceTab} />);
    const editor = await screen.findByRole("textbox", {
      name: "Edit src/example.ts",
    });
    act(() => viewForEditor(editor).dispatch({ selection: { anchor: 16 } }));

    fireEvent.keyDown(editor, { key: "F12" });
    const declaration = content.indexOf("example() {}");
    // The caret moves before the status is set, a render later: wait for the
    // status, then check the caret.
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "Moved to local symbol.",
      ),
    );
    expect(editorSelection(editor)).toEqual({
      start: declaration,
      end: declaration,
    });
  });

  it("keeps F12's command-time identifier when the caret moves during loading", async () => {
    const content =
      "alpha(); beta();\nfunction alpha() {}\nfunction beta() {}\n";
    setReadyEditor(sourceTab, content);
    render(<FileSurface tab={sourceTab} />);
    const editor = await screen.findByRole("textbox", {
      name: "Edit src/example.ts",
    });
    act(() => viewForEditor(editor).dispatch({ selection: { anchor: 2 } }));
    fireEvent.keyDown(editor, { key: "F12" });
    act(() => viewForEditor(editor).dispatch({ selection: { anchor: 11 } }));
    const declaration = content.indexOf("alpha() {}");
    await waitFor(() =>
      expect(editorSelection(editor)).toEqual({
        start: declaration,
        end: declaration,
      }),
    );
  });

  it("says so and leaves the caret when the File declares no such name", async () => {
    const content = "missing();\nconst other = 1;\n";
    setReadyEditor(sourceTab, content);
    render(<FileSurface tab={sourceTab} />);
    const editor = await screen.findByRole("textbox", {
      name: "Edit src/example.ts",
    });
    act(() => viewForEditor(editor).dispatch({ selection: { anchor: 2 } }));

    fireEvent.keyDown(editor, { key: "F12" });
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "No declaration in this file for that name.",
      ),
    );
    expect(editorSelection(editor)).toEqual({ start: 2, end: 2 });
  });
});

describe("FileSurface Markdown Preview", () => {
  const markdownTab: WorkbenchTab = {
    ...tab,
    id: "file:docs/readme.md",
    title: "readme.md",
    resource: { rootId: "root-a", relativePath: "docs/readme.md" },
  };

  it("opens Agent Markdown as rendered content and offers View source", async () => {
    setReadyEditor(markdownTab, "# Agent notes\n\nReady for review.");
    useWorkbenchStore.setState({
      project: { id: "project-a", name: "Sage", roots: [] },
    });
    render(<FileSurface tab={markdownTab} readOnly />);
    // The preview loads lazily; do not rely on an earlier test's load.
    await settleLazyModules();

    expect(
      screen.getByRole("navigation", { name: "File path" }),
    ).toHaveTextContent("Sagedocsreadme.md");
    expect(screen.getByRole("heading", { name: "Agent notes" })).toBeVisible();
    expect(screen.getByText("Ready for review.")).toBeVisible();
    expect(
      screen.queryByRole("textbox", { name: "Edit docs/readme.md" }),
    ).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "View source" }));
    expect(
      await screen.findByRole("textbox", { name: "Edit docs/readme.md" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("article", { name: "Markdown preview" }),
    ).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "View preview" }));
    expect(screen.getByRole("heading", { name: "Agent notes" })).toBeVisible();
  });

  it("hides Preview on non-markdown files", async () => {
    setReadyEditor(tab, "plain");
    render(<FileSurface tab={tab} />);
    await screen.findByRole("textbox", { name: `Edit ${path}` });
    expect(screen.queryByRole("button", { name: "Preview file" })).toBeNull();
  });

  it("unmounts the editor while previewing live buffer markdown", async () => {
    setReadyEditor(
      markdownTab,
      "# Title\n\nHello **world** and [docs](https://example.test).",
    );
    render(<FileSurface tab={markdownTab} />);
    const editor = await screen.findByRole("textbox", {
      name: "Edit docs/readme.md",
    });

    fireEvent.click(screen.getByRole("button", { name: "Preview file" }));

    expect(
      screen.queryByRole("textbox", { name: "Edit docs/readme.md" }),
    ).toBeNull();
    expect(
      screen.getByRole("article", { name: "Markdown preview" }),
    ).toBeVisible();
    expect(screen.getByRole("heading", { name: "Title" })).toBeVisible();
    expect(
      screen.getByText(
        (_, element) =>
          element?.tagName === "P" &&
          element.textContent === "Hello world and docs.",
      ),
    ).toBeVisible();
    expect(screen.getByText("world", { selector: "strong" })).toBeVisible();
    expect(screen.queryByText("https://example.test")).toBeNull();
    expect(
      screen.getByRole("button", { name: "Return to editor" }),
    ).toBeVisible();

    const surface = screen.getByLabelText("File editor docs/readme.md");
    fireEvent.keyDown(surface, { key: "f", ctrlKey: true });
    expect(screen.queryByRole("search", { name: "Find in file" })).toBeNull();
    fireEvent.keyDown(surface, { key: "Escape" });
    expect(
      await screen.findByRole("textbox", { name: "Edit docs/readme.md" }),
    ).toBeVisible();
    expect(editor).not.toBeInTheDocument();
  });

  it("draws mermaid fences in the live markdown preview", async () => {
    setReadyEditor(
      markdownTab,
      ["```mermaid", "graph TD", "A --> B", "```"].join("\n"),
    );
    render(<FileSurface tab={markdownTab} />);
    await screen.findByRole("textbox", { name: "Edit docs/readme.md" });
    fireEvent.click(screen.getByRole("button", { name: "Preview file" }));
    expect(
      await screen.findByRole(
        "img",
        { name: "Mermaid diagram" },
        { timeout: 5_000 },
      ),
    ).toBeVisible();
    expect(
      await screen.findByRole("button", { name: "Copy diagram source" }),
    ).toBeVisible();
  });

  it("previews standalone mermaid files as diagrams", async () => {
    const mermaidTab: WorkbenchTab = {
      ...tab,
      id: "file:docs/flow.mmd",
      title: "flow.mmd",
      resource: { rootId: "root-a", relativePath: "docs/flow.mmd" },
    };
    setReadyEditor(mermaidTab, "graph TD\nA --> B");
    render(<FileSurface tab={mermaidTab} />);
    await screen.findByRole("textbox", { name: "Edit docs/flow.mmd" });
    fireEvent.click(screen.getByRole("button", { name: "Preview file" }));
    expect(
      screen.getByRole("article", { name: "Diagram preview" }),
    ).toBeVisible();
    expect(
      await screen.findByRole("img", { name: "Mermaid diagram" }),
    ).toBeVisible();
  });

  it("shows a non-alarming missing-file notice with one-click Close tab and Retry", async () => {
    const missingResource = {
      rootId: "root-a",
      relativePath: "qa-perf-scratch/big.ts",
    };
    const missingTab: WorkbenchTab = {
      ...tab,
      id: "file:qa-perf-scratch/big.ts",
      title: "big.ts",
      resource: missingResource,
    };
    const closeTab = vi.fn();
    const loadEditor = vi.fn(async () => undefined);
    useWorkbenchStore.setState({
      tabs: [missingTab],
      activeTabId: missingTab.id,
      activeEditor: {
        phase: "error",
        resource: missingResource,
        message:
          "filesystem operation failed: The system cannot find the file specified. (os error 2)",
        kind: "notFound",
      },
      closeTab,
      loadEditor,
    });

    render(<FileSurface tab={missingTab} />);
    expect(
      screen.getByText("qa-perf-scratch/big.ts was not found on disk"),
    ).toBeVisible();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(
      screen.queryByText(/Could not open qa-perf-scratch\/big\.ts/),
    ).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(loadEditor).toHaveBeenCalledWith(missingResource);

    fireEvent.click(screen.getByRole("button", { name: "Close tab" }));
    expect(closeTab).toHaveBeenCalledWith(missingTab.id);
  });
});
