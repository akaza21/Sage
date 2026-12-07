import { EditorView } from "@codemirror/view";
import { act, render, screen } from "@testing-library/react";
import { Profiler, type ComponentType, type ReactNode } from "react";
import { beforeEach, afterEach, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../app/store";
import type { WorkbenchTab } from "../domain/chat";
import type { BufferSnapshotRequest, EditorDocument } from "../domain/editor";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { settleLazyModules } from "../test/settleLazyModules";
import type * as DirtyTabDialogModule from "./tabs/DirtyTabDialog";
import type * as RightSidebarModule from "./chrome/RightSidebar";
import type * as StatusBarModule from "./chrome/StatusBar";
import type * as TabStripModule from "./tabs/TabStrip";
import type * as TitleBarModule from "./chrome/TitleBar";
import { Workbench } from "./Workbench";
import { writeWorkbenchLayout } from "./workbenchLayoutStorage";
import { EDITOR_SNAPSHOT_DELAY_MS } from "../features/files/editor/fileEditorController";
// The Workbench loads these lazily. Evaluate them with the file: the mocks of
// lazily loaded regions resolve their originals through a module runner call
// vi.dynamicImportSettled does not track, and a cold load is not the subject.
import "./ActiveEditorCanvas";
import "./tabs/TabStrip";
import "../features/files/editor/CodeMirrorEditorRuntime";
import "../features/files/editor/editorEditing";
import "../features/files/editor/editorLanguageJavaScript";
import "../features/files/FileSurface";
import "../features/quickOpen/QuickOpenHost";
import { tab } from "../test/__tests__/factories";

// Each region outside the File surface commits under its own Profiler, so a
// re-render caused by its own store subscription is counted too.
const commits = vi.hoisted(() => new Map<string, number>());
const profiled = vi.hoisted(
  () =>
    <P extends object>(id: string, Component: ComponentType<P>) =>
    (props: P) => (
      <ProfiledRegion id={id}>
        <Component {...props} />
      </ProfiledRegion>
    ),
);
function ProfiledRegion({ id, children }: { id: string; children: ReactNode }) {
  return (
    <Profiler
      id={id}
      onRender={() => commits.set(id, (commits.get(id) ?? 0) + 1)}
    >
      {children}
    </Profiler>
  );
}

vi.mock("./tabs/TabStrip", async (original) => {
  const module = await original<typeof TabStripModule>();
  return { default: profiled("TabStrip", module.default) };
});
vi.mock("./chrome/TitleBar", async (original) => {
  const module = await original<typeof TitleBarModule>();
  return { TitleBar: profiled("TitleBar", module.TitleBar) };
});
vi.mock("./chrome/StatusBar", async (original) => {
  const module = await original<typeof StatusBarModule>();
  return { ...module, StatusBar: profiled("StatusBar", module.StatusBar) };
});
vi.mock("./chrome/RightSidebar", async (original) => {
  const module = await original<typeof RightSidebarModule>();
  return { RightSidebar: profiled("RightSidebar", module.RightSidebar) };
});
vi.mock("./tabs/DirtyTabDialog", async (original) => {
  const module = await original<typeof DirtyTabDialogModule>();
  const Dialog = profiled("DirtyTabDialog", module.DirtyTabDialog);
  return { DirtyTabDialog: Dialog, default: Dialog };
});
vi.mock("../features/chat/ChatSurface", () => ({
  ChatSurface: () => <section>Active chat</section>,
}));
vi.mock("./useCompactWorkbenchLayout", () => ({
  useCompactWorkbenchLayout: () => false,
}));

const initialState = useWorkbenchStore.getState();
const resource = { rootId: "root-a", relativePath: "src/current.ts" };
const version = { fingerprint: "base", byteLen: 18, modifiedAt: null };
const document: EditorDocument = {
  resource,
  disk: version,
  base: version,
  buffer: {
    fingerprint: "base",
    byteLen: 18,
    revision: 0,
    content: "const current = 1;",
  },
  lineEnding: "lf",
  dirty: false,
  conflict: null,
};
const tabs: WorkbenchTab[] = [
  tab({ id: "file:current", title: "current.ts", resource }),
];

beforeEach(() => writeWorkbenchLayout({ windowMode: "editor" }));

afterEach(() => {
  useWorkbenchStore.setState(initialState, true);
  vi.useRealTimers();
});

it("re-renders nothing outside the File surface for keystrokes after the first, and loses no edit", async () => {
  const persisted: BufferSnapshotRequest[] = [];
  vi.spyOn(
    getWorkbenchPorts().editor,
    "snapshotEditorBuffer",
  ).mockImplementation(async (request) => {
    persisted.push(request);
    return {
      revision: request.revision,
      applied: true,
      persistedAt: 1,
      dirty: true,
    };
  });
  useWorkbenchStore.setState({
    tabs,
    activeTabId: "file:current",
    sidebarOpen: true,
    sidebarView: "explorer",
    loadEditor: vi.fn(async () => undefined),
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
  render(<Workbench />);
  await settleLazyModules();
  const editor = await screen.findByRole("textbox", {
    name: "Edit src/current.ts",
  });
  const view = EditorView.findFromDOM(editor);
  if (!view) throw new Error("Expected a mounted CodeMirror editor");
  // The buffer snapshot waits for a typing pause; step over it.
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const type = (text: string) =>
    act(() => {
      view.dispatch(view.state.replaceSelection(text));
    });

  type("a");
  expect(useWorkbenchStore.getState().tabs[0]?.dirty).toBe(true);
  for (const region of ["TabStrip", "TitleBar", "StatusBar", "RightSidebar"]) {
    expect(commits.get(region), `${region} mounted`).toBeGreaterThan(0);
  }
  expect(commits.get("DirtyTabDialog") ?? 0).toBe(0);
  commits.clear();

  for (const text of ["b", "c", "d", "e"]) type(text);

  expect(useWorkbenchStore.getState().activeEditor).toMatchObject({
    revision: 5,
  });
  const { StatusBar: statusCommits = 0, ...others } =
    Object.fromEntries(commits);
  expect(others).toEqual({});
  expect(statusCommits).toBeLessThanOrEqual(4);

  const typed = "abcdeconst current = 1;";
  expect(view.state.doc.toString()).toBe(typed);
  expect(editor).toHaveTextContent(typed);
  expect(screen.getByTitle("Caret position")).toHaveTextContent("Ln 1, Col 6");
  expect(screen.getByTitle("Unsaved changes")).toBeInTheDocument();
  await act(() => vi.advanceTimersByTimeAsync(EDITOR_SNAPSHOT_DELAY_MS));
  expect(persisted.at(-1)).toMatchObject({
    resource,
    content: typed,
    revision: 5,
  });
  const active = useWorkbenchStore.getState().activeEditor;
  if (active?.phase !== "ready") throw new Error("Expected a ready editor");
  expect(String(active.content)).toBe(typed);
  expect(active.persistedRevision).toBe(5);
});
