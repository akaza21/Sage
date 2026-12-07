import { renderHook } from "@testing-library/react";
import { Text } from "@codemirror/state";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useEditorSettingsStore } from "../../../app/editor/editorSettingsStore";
import { DEFAULT_EDITOR_SETTINGS } from "../../../domain/editorSettingsCatalogue";
import type { EditorDocument } from "../../../domain/workbench";
import { createBrowserWorkbenchPorts } from "../../../../tests/ui/simulator/browserWorkbenchPorts";
import type { EditorPort } from "../../../ports/workbenchPorts";
import {
  getWorkbenchPorts,
  resetWorkbenchPortsForTests,
} from "../../../ports/workbenchRuntime";
import {
  type ActiveEditorState,
  type EditorStateBridge,
  getFileEditorController,
} from "./fileEditorController";
import {
  EDITOR_AUTO_SAVE_DELAY_MS,
  registerSaveFormatting,
  useFileEditorLifecycle,
} from "./useFileEditorLifecycle";

const savedResource = {
  rootId: "root-notes",
  relativePath: "journal/today.md",
};
const discardedResource = {
  rootId: "root-scratch",
  relativePath: "drafts/idea.txt",
};
const version = { fingerprint: "base", byteLen: 5, modifiedAt: null };
const document: EditorDocument = {
  resource: savedResource,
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
function fakeEditorPort(): EditorPort {
  return {
    readTextFile: vi.fn(),
    openEditorDocument: vi.fn(),
    snapshotEditorBuffer: vi.fn(),
    saveEditorDocument: vi.fn(),
    discardEditorBuffer: vi.fn(),
    rebaseEditorBuffer: vi.fn(),
    watchEditorDocument: vi.fn(),
  } as EditorPort;
}

function bindEditorPort(editor: EditorPort) {
  getWorkbenchPorts().editor = editor;
  return getFileEditorController();
}

afterEach(() => {
  vi.useRealTimers();
  resetWorkbenchPortsForTests();
  useEditorSettingsStore.setState({ settings: DEFAULT_EDITOR_SETTINGS });
});

describe("file editor controller seam", () => {
  it("bounds native load and recovery diagnostics before retaining them", async () => {
    const editor = fakeEditorPort();
    const controller = bindEditorPort(editor);
    let active: ActiveEditorState = controller.ready(document);
    const bridge: EditorStateBridge = {
      getActiveEditor: () => active,
      setActiveEditor: (next) => {
        active = next;
      },
    };
    const raw = "filesystem operation failed: " + "diagnostic ".repeat(200);
    controller.failLoad(savedResource, new Error(raw), bridge);
    expect(active).toMatchObject({
      phase: "error",
      message: raw.slice(0, 1024),
    });
    active = controller.ready(document);
    controller.updateContent(bridge, "edited\n");
    vi.mocked(editor.snapshotEditorBuffer).mockRejectedValue(new Error(raw));
    await expect(controller.flush(bridge)).rejects.toThrow(raw);
    expect(active).toMatchObject({
      phase: "ready",
      unstored: raw.slice(0, 1024),
      content: "edited\n",
    });
  });

  it("uses one shared controller to coordinate load, flush, save, and discard", async () => {
    vi.useFakeTimers();
    const editor = fakeEditorPort();
    vi.mocked(editor.openEditorDocument).mockResolvedValue(document);
    vi.mocked(editor.snapshotEditorBuffer).mockResolvedValue({
      revision: 1,
      applied: true,
      persistedAt: 1,
      dirty: true,
    });
    vi.mocked(editor.saveEditorDocument).mockResolvedValue({
      outcome: "saved",
      document,
    });
    vi.mocked(editor.discardEditorBuffer).mockResolvedValue(document);
    const controller = bindEditorPort(editor);
    let activeEditor = controller.ready(document);
    const editorState: EditorStateBridge = {
      getActiveEditor: () => activeEditor,
      setActiveEditor: (next) => {
        activeEditor = next;
      },
    };

    expect(getFileEditorController()).toBe(controller);

    await expect(controller.load(savedResource)).resolves.toBe(document);
    controller.updateContent(editorState, "edited\n");
    controller.scheduleSnapshot(() => controller.flush(editorState));
    await controller.save(editorState, () => true);
    await vi.advanceTimersByTimeAsync(750);
    expect(editor.snapshotEditorBuffer).toHaveBeenCalledTimes(1);

    controller.scheduleSnapshot(() => controller.flush(editorState));
    activeEditor = controller.ready({
      ...document,
      resource: discardedResource,
    });
    await controller.discard(editorState, () => true);

    expect(editor.openEditorDocument).toHaveBeenCalledWith(savedResource);
    expect(editor.snapshotEditorBuffer).toHaveBeenCalledTimes(1);
    expect(editor.snapshotEditorBuffer).toHaveBeenLastCalledWith(
      expect.objectContaining({
        resource: savedResource,
        content: "edited\n",
        revision: 1,
      }),
    );
    expect(editor.saveEditorDocument).toHaveBeenCalledWith({
      rootId: "root-notes",
      relativePath: "journal/today.md",
    });
    expect(editor.discardEditorBuffer).toHaveBeenCalledWith(
      {
        rootId: "root-scratch",
        relativePath: "drafts/idea.txt",
      },
      undefined,
    );
    await vi.advanceTimersByTimeAsync(750);
    expect(editor.snapshotEditorBuffer).toHaveBeenCalledTimes(1);
    vi.useRealTimers();
  });

  it("takes the editor's answer for dirty state and builds text only for snapshots", async () => {
    const editor = fakeEditorPort();
    vi.mocked(editor.snapshotEditorBuffer).mockImplementation(
      async (request) => ({
        revision: request.revision,
        applied: true,
        persistedAt: 1,
        dirty: true,
      }),
    );
    const controller = bindEditorPort(editor);
    let activeEditor = controller.ready(document);
    const dirtyUpdates: (boolean | undefined)[] = [];
    const editorState: EditorStateBridge = {
      getActiveEditor: () => activeEditor,
      setActiveEditor: (next, update) => {
        activeEditor = next;
        if (update?.dirty !== undefined) dirtyUpdates.push(update.dirty);
      },
    };
    const sameLength = Text.of(["bass", ""]);
    const toString = vi.spyOn(Text.prototype, "toString");
    controller.updateContent(editorState, sameLength, {
      content: "base\n",
      unchanged: false,
    });
    const typedBack = Text.of(["base", ""]);
    controller.updateContent(editorState, typedBack, {
      content: "base\n",
      unchanged: true,
    });
    expect(dirtyUpdates).toEqual([true, false]);
    expect(toString).not.toHaveBeenCalled();

    controller.updateContent(editorState, sameLength, {
      content: "other",
      unchanged: true,
    });
    expect(dirtyUpdates.at(-1)).toBe(true);

    toString.mockClear();
    controller.updateContent(editorState, Text.of(["base", "x"]));
    expect(dirtyUpdates.at(-1)).toBe(true);
    expect(toString).not.toHaveBeenCalled();
    controller.updateContent(editorState, sameLength);

    await controller.flush(editorState);
    expect(editor.snapshotEditorBuffer).toHaveBeenCalledWith(
      expect.objectContaining({ content: "bass\n", revision: 5 }),
    );
    toString.mockRestore();
  });

  it("persists the latest edit, bounds a flush that never catches up, and saves the exact bytes", async () => {
    const editor = createBrowserWorkbenchPorts().editor;
    const resource = {
      rootId: "root-controller-seam",
      relativePath: "notes/bounded.txt",
    };
    const controller = bindEditorPort(editor);
    let activeEditor: ActiveEditorState | null = null;
    const dirtyUpdates: boolean[] = [];
    const bridge: EditorStateBridge = {
      getActiveEditor: () => activeEditor,
      setActiveEditor: (next, update) => {
        activeEditor = next;
        if (update?.dirty !== undefined) dirtyUpdates.push(update.dirty);
      },
    };
    const ready = () => {
      if (activeEditor?.phase !== "ready") throw new Error("not ready");
      return activeEditor;
    };
    try {
      const opened = await controller.load(resource, bridge);
      const original = opened.buffer.content;

      controller.updateContent(bridge, "first draft\n");
      controller.updateContent(bridge, "second draft\n");
      await controller.flush(bridge);
      expect(ready()).toMatchObject({
        revision: 2,
        persistedRevision: 2,
        persisting: false,
      });
      expect(dirtyUpdates.at(-1)).toBe(true);
      const reopened = await editor.openEditorDocument(resource);
      expect(reopened.buffer).toMatchObject({
        content: "second draft\n",
        revision: 2,
      });
      expect(reopened.dirty).toBe(true);
      expect((await editor.readTextFile(resource)).content).toBe(original);

      const persist = editor.snapshotEditorBuffer.bind(editor);
      const typing = vi
        .spyOn(editor, "snapshotEditorBuffer")
        .mockImplementation(async (request) => {
          const ack = await persist(request);
          controller.updateContent(bridge, `typed after ${request.revision}\n`);
          return ack;
        });
      controller.updateContent(bridge, "third draft\n");
      await expect(controller.flush(bridge)).rejects.toThrow(/revision limit/);
      typing.mockRestore();
      const afterBound = ready();
      expect(afterBound.revision).toBe(afterBound.persistedRevision + 1);
      expect(afterBound.persisting).toBe(false);
      expect((await editor.openEditorDocument(resource)).buffer).toMatchObject({
        content: `typed after ${afterBound.persistedRevision - 1}\n`,
        revision: afterBound.persistedRevision,
      });

      controller.updateContent(bridge, "saved bytes\n");
      const result = await controller.save(bridge, () => true);
      expect(result?.outcome).toBe("saved");
      expect((await editor.readTextFile(resource)).content).toBe(
        "saved bytes\n",
      );
      expect(ready()).toMatchObject({
        content: "saved bytes\n",
        saving: false,
        persisting: false,
      });
      expect(ready().revision).toBe(ready().persistedRevision);
      expect(ready().document.dirty).toBe(false);
      expect(dirtyUpdates.at(-1)).toBe(false);
      expect((await editor.openEditorDocument(resource)).dirty).toBe(false);
    } finally {
      await editor.discardEditorBuffer(resource);
    }
  });

  it("trims trailing whitespace and inserts a final newline on save", async () => {
    registerSaveFormatting();
    const editor = fakeEditorPort();
    vi.mocked(editor.snapshotEditorBuffer).mockResolvedValue({
      revision: 2,
      applied: true,
      persistedAt: 1,
      dirty: true,
    });
    vi.mocked(editor.saveEditorDocument).mockResolvedValue({
      outcome: "saved",
      document: {
        ...document,
        buffer: { ...document.buffer, content: "line 1\nline 2\n" },
      },
    });
    useEditorSettingsStore.setState({
      settings: {
        ...DEFAULT_EDITOR_SETTINGS,
        "files.trimTrailingWhitespace": true,
        "files.insertFinalNewline": true,
      },
    });
    const controller = bindEditorPort(editor);
    let activeEditor = controller.ready(document);
    const bridge: EditorStateBridge = {
      getActiveEditor: () => activeEditor,
      setActiveEditor: (next) => {
        activeEditor = next;
      },
    };
    controller.updateContent(bridge, "line 1   \t\nline 2  ");
    const saved = await controller.save(bridge, () => true);
    expect(saved?.outcome).toBe("saved");
    expect(editor.snapshotEditorBuffer).toHaveBeenCalledWith(
      expect.objectContaining({ content: "line 1\nline 2\n" }),
    );
    expect(editor.saveEditorDocument).toHaveBeenCalledWith(savedResource);
  });

  it("auto-saves dirty editable documents after the delay when enabled and skips read-only views", async () => {
    vi.useFakeTimers();
    const editor = fakeEditorPort();
    const controller = bindEditorPort(editor);
    const loadEditor = vi.fn(async () => undefined);
    const flushActiveEditor = vi.fn(async () => undefined);
    const saveActiveEditor = vi.fn(async () => true);

    useEditorSettingsStore.setState({
      settings: { ...DEFAULT_EDITOR_SETTINGS, "files.autoSave": "afterDelay" },
    });

    const dirtyReady = {
      ...controller.ready(document),
      revision: 1,
      persistedRevision: 1,
    };

    const { rerender, unmount } = renderHook(
      ({ readOnly }: { readOnly: boolean }) =>
        useFileEditorLifecycle(controller, {
          resource: savedResource,
          editor: dirtyReady,
          dirty: true,
          readOnly,
          loadEditor,
          flushActiveEditor,
          saveActiveEditor,
        }),
      { initialProps: { readOnly: true } },
    );

    await vi.advanceTimersByTimeAsync(EDITOR_AUTO_SAVE_DELAY_MS + 50);
    expect(saveActiveEditor).not.toHaveBeenCalled();

    rerender({ readOnly: false });
    await vi.advanceTimersByTimeAsync(EDITOR_AUTO_SAVE_DELAY_MS - 1);
    expect(saveActiveEditor).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(1);
    expect(saveActiveEditor).toHaveBeenCalledTimes(1);
    unmount();
  });
});
