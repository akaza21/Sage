import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useEditorSettingsStore } from "../../app/editorSettingsStore";
import { useWorkbenchStore } from "../../app/store";
import type {
  EditorDocument,
  FileGitBase,
  RootRepositoryStatus,
  WorkbenchTab,
} from "../../domain/workbench";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { FileSurface } from "./FileSurface";
// Preload the lazy modules, so their cold import is not paid inside the first
// test's wait.
import "./CodeMirrorEditorRuntime";
import "./editorEditing";
import "./gitGutter";
import { createGutterWorkerCore } from "./gitGutter/gutterWorkerCore";

// jsdom has no Worker (a platform edge): this one runs the gutter worker's
// own message core in-process, behind the real worker pool.
class InProcessGutterWorker {
  private readonly core = createGutterWorkerCore();
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onerror: (() => void) | null = null;
  onmessageerror: (() => void) | null = null;
  postMessage(request: Parameters<typeof this.core.handle>[0]) {
    const result = this.core.handle(request);
    if (result) queueMicrotask(() => this.onmessage?.({ data: result }));
  }
  terminate() {}
}
vi.stubGlobal("Worker", InProcessGutterWorker);

const resource = { rootId: "root-a", relativePath: "gutter.txt" };
const version = { fingerprint: "disk", byteLen: 9, modifiedAt: null };
const document: EditorDocument = {
  resource,
  disk: version,
  base: version,
  buffer: {
    fingerprint: "disk",
    byteLen: 9,
    revision: 0,
    content: "one\nTWO\n",
  },
  lineEnding: "lf",
  dirty: false,
  conflict: null,
};
const tab: WorkbenchTab = {
  id: "file:gutter.txt",
  kind: "file",
  title: "gutter.txt",
  position: 1,
  pinned: false,
  dirty: false,
  resource,
};
const root = (): RootRepositoryStatus => ({
  rootId: "root-a",
  state: "repository",
  branch: "main",
  changes: [],
  truncated: false,
  elapsedMs: 1,
  message: null,
});
const initialState = useWorkbenchStore.getState();
const initialSettings = useEditorSettingsStore.getState();

function setReady(state: RootRepositoryStatus["state"] = "repository") {
  useWorkbenchStore.setState({
    tabs: [tab],
    activeTabId: tab.id,
    repositories: {
      roots: [{ ...root(), state }],
      truncated: false,
      elapsedMs: 1,
    },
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
}

function stubBase(staged = () => ({ oid: "oid-1", content: "one\ntwo\n" })) {
  return vi
    .spyOn(getWorkbenchPorts().repository, "getFileGitBase")
    .mockImplementation(async (_resource, knownOid): Promise<FileGitBase> => {
      const { oid, content } = staged();
      return knownOid === oid
        ? { state: "unchanged", oid }
        : { state: "ready", oid, content };
    });
}

afterEach(() => {
  cleanup();
  useWorkbenchStore.setState(initialState, true);
  useEditorSettingsStore.setState(initialSettings, true);
  vi.restoreAllMocks();
});

describe("FileSurface change markers (EP-14)", () => {
  it.each(["status change", "finished refresh"])(
    "reloads staged text on a %s and clears visible markers",
    async (refresh) => {
      let staged = { oid: "oid-1", content: "one\ntwo\n" };
      stubBase(() => staged);
      setReady();
      const { container } = render(<FileSurface tab={tab} />);
      await screen.findByRole("textbox", { name: "Edit gutter.txt" });
      await waitFor(
        () =>
          expect(
            container.querySelector(".git-gutter-marker--modified"),
          ).not.toBeNull(),
        { timeout: 2_000 },
      );
      staged = { oid: "oid-2", content: document.buffer.content };
      if (refresh === "status change") {
        useWorkbenchStore.setState((state) => ({
          repositories: { ...state.repositories, roots: [root()] },
        }));
      } else {
        // Staging another hunk can leave status equal, preserving the root.
        useWorkbenchStore.setState({ repositoryRefreshing: true });
        useWorkbenchStore.setState({ repositoryRefreshing: false });
      }
      await waitFor(() =>
        expect(container.querySelector(".git-gutter-marker")).toBeNull(),
      );
    },
  );

  it("gives the Agent pane's read-only File no gutter and asks Git nothing", async () => {
    const getBase = stubBase();
    setReady();
    const { container } = render(<FileSurface tab={tab} readOnly />);
    await screen.findByRole("textbox", { name: "Edit gutter.txt" });
    await new Promise((resolve) => setTimeout(resolve, 400));
    expect(container.querySelector(".git-gutter")).toBeNull();
    expect(getBase).not.toHaveBeenCalled();
  });

  it.each([
    ["the setting is off", "repository", false],
    ["the root is not a repository", "notRepository", true],
  ] as const)("adds no gutter when %s", async (_name, state, on) => {
    const getBase = stubBase();
    useEditorSettingsStore.setState((current) => ({
      settings: { ...current.settings, "editor.gitGutter": on },
    }));
    setReady(state);
    const { container } = render(<FileSurface tab={tab} />);
    await screen.findByRole("textbox", { name: "Edit gutter.txt" });
    await new Promise((resolve) => setTimeout(resolve, 400));
    expect(container.querySelector(".git-gutter")).toBeNull();
    expect(getBase).not.toHaveBeenCalled();
  });
});
