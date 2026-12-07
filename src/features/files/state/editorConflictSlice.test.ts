import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { resourceKey, sameResource } from "../../../domain/resourceIdentity";
import type { WorkbenchTab } from "../../../domain/chat";
import type { ResourceRef } from "../../../domain/resource";
import type { EditorDocument } from "../../../domain/editor";
import { FileEditorNotices } from "../editor/FileEditorNotices";
import { SaveAllNotice } from "../SaveAllNotice";
import { applyEditorExternalWatchNotice } from "../editor/editorExternalWatch";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { resetBrowserDesktopForTests } from "../../../../tests/ui/simulator/browserDesktop";
import { browserEditor } from "../../../../tests/ui/simulator/browserEditor";
import {
  browserDirectories,
  browserRef,
  browserSnapshot,
} from "../../../../tests/ui/simulator/browserWorkspaceFixture";
import {
  CHANGED_ON_DISK,
  closeEditorWithoutSaving,
  DELETED_ON_DISK,
  keepActiveEditorBuffer,
  reloadActiveEditor,
  saveAllEditors,
} from "./editorConflictActions";
import { storeEditorBridge } from "../../../app/editor/editorOperations";
import { useWorkbenchStore } from "../../../app/store";
import { tab as makeTab } from "../../../test/__tests__/factories";

// These run against the browser runtime's in-memory files, which keep the
// native rules: a buffer remembers its disk version and a save refuses once
// disk has moved on.
const editor = getWorkbenchPorts().editor;
const store = () => useWorkbenchStore.getState();

function ActiveFileNotices({
  document,
  editable,
}: {
  document: EditorDocument;
  editable: boolean;
}) {
  const active = useWorkbenchStore((state) => state.activeEditor);
  const ready = active?.phase === "ready" ? active : null;
  return createElement(FileEditorNotices, {
    editor: {
      document,
      message: ready?.message ?? null,
      details: ready?.details,
      unstored: ready?.unstored,
      failure: ready?.failure,
    },
    editable,
  });
}
const bridge = storeEditorBridge(
  useWorkbenchStore.setState,
  useWorkbenchStore.getState,
);

let fileNumber = 0;
const nextFile = () => browserRef(`src/conflict-${(fileNumber += 1)}.ts`);

const fileTab = (resource: ResourceRef, position: number): WorkbenchTab =>
  makeTab({
    id: `file:${resourceKey(resource)}`,
    title: resource.relativePath,
    position,
    resource,
  });

const tabOf = (resource: ResourceRef) =>
  store().tabs.find((tab) => sameResource(tab.resource, resource))!;

const diskText = async (resource: ResourceRef) =>
  (await editor.readTextFile(resource)).content;

function openTabs(...resources: ResourceRef[]) {
  useWorkbenchStore.setState({
    tabs: resources.map(fileTab),
    activeTabId: fileTab(resources[0], 0).id,
    activeEditor: null,
  });
}

async function edit(resource: ResourceRef, content: string) {
  await store().loadEditor(resource);
  store().updateEditorContent(content);
}

async function backgroundBuffer(resource: ResourceRef, content: string) {
  const document = await editor.openEditorDocument(resource);
  await editor.snapshotEditorBuffer({
    resource,
    base: document.base,
    lineEnding: document.lineEnding,
    content,
    revision: 1,
  });
  useWorkbenchStore.setState((state) => ({
    tabs: state.tabs.map((tab) =>
      sameResource(tab.resource, resource) ? { ...tab, dirty: true } : tab,
    ),
  }));
}

function changeOnDisk(resource: ResourceRef, content: string | null) {
  browserEditor.changeOnDisk(resource, content);
  return applyEditorExternalWatchNotice(
    { resource, generation: 1, kind: content === null ? "deleted" : "changed" },
    bridge,
    editor,
  );
}

const activeFile = () => readyEditor().resource;

function readyEditor() {
  const active = store().activeEditor;
  if (active?.phase !== "ready") throw new Error("no ready editor");
  return active;
}

beforeEach(() => {
  resetBrowserDesktopForTests();
  useWorkbenchStore.setState({
    phase: "ready",
    project: browserSnapshot.project,
    projectGeneration: 1,
    nativeTransitionEpoch: browserSnapshot.transitionEpoch,
    projectTransitioning: false,
    saveAllReport: null,
  });
});

afterEach(() => {
  resetBrowserDesktopForTests();
});

it.each(["reload", "discard"] as const)(
  "keeps rejected %s diagnostics bounded and behind Details beside the conflict",
  async (action) => {
    const resource = nextFile();
    openTabs(resource);
    await edit(resource, "// keep my edits");
    await store().flushActiveEditor();
    await changeOnDisk(resource, "// changed elsewhere");
    const raw =
      "filesystem operation failed: The process cannot access the file because it is being used by another process. (os error 32) " +
      "diagnostic ".repeat(200);
    vi.spyOn(editor, "discardEditorBuffer").mockRejectedValue(new Error(raw));
    render(
      createElement(ActiveFileNotices, {
        document: readyEditor().document,
        editable: true,
      }),
    );
    const conflict = await screen.findByRole("group", {
      name: "External change",
    });
    if (action === "reload") {
      fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    } else {
      await act(async () => {
        expect(await store().discardActiveEditor()).toBe(false);
      });
    }
    const failure = await screen.findByRole("alert");
    expect(failure).toHaveTextContent(
      action === "reload"
        ? "Could not reload this file."
        : "Could not discard changes.",
    );
    expect(failure).not.toHaveTextContent("filesystem operation failed");
    expect(conflict).toHaveTextContent("This file changed outside Sage.");
    expect(readyEditor().content).toBe("// keep my edits");
    expect(readyEditor().details).toBe(raw.slice(0, 1024));
    expect(store().error).not.toContain("filesystem operation failed");
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    const details = failure.querySelector(".notice__details");
    expect(details?.textContent).toBe(raw.slice(0, 1024));
    expect(details).toHaveAttribute("aria-live", "off");
    act(() => store().updateEditorContent("// next edit"));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(readyEditor().details).toBeUndefined();
  },
);

it("announces each failed operation afresh, with its own Details closed", async () => {
  const resource = nextFile();
  openTabs(resource);
  await edit(resource, "// mine");
  await store().flushActiveEditor();
  await changeOnDisk(resource, "// theirs");
  vi.spyOn(editor, "rebaseEditorBuffer").mockRejectedValue(
    new Error("keep diagnostic (os error 32)"),
  );
  vi.spyOn(editor, "discardEditorBuffer")
    .mockRejectedValueOnce(new Error("reload diagnostic (os error 32)"))
    .mockRejectedValueOnce(new Error("retry diagnostic (os error 32)"));
  render(
    createElement(ActiveFileNotices, {
      document: readyEditor().document,
      editable: true,
    }),
  );
  const banner = await screen.findByRole("group", { name: "External change" });
  const failure = async (sentence: string) =>
    (await screen.findByText(sentence)).closest<HTMLElement>(
      "[data-notice-identity]",
    )!;
  // Announced, collapsed, and opening Details shows this failure's diagnostic.
  const expectNew = (notice: HTMLElement, diagnostic: string) => {
    expect(notice).toHaveAttribute("role", "alert");
    expect(notice).toHaveAttribute("aria-live", "assertive");
    const toggle = within(notice).getByRole("button", { name: "Details" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(notice.querySelector(".notice__details")).toBeNull();
    fireEvent.click(toggle);
    expect(notice.querySelector(".notice__details")?.textContent).toBe(
      diagnostic,
    );
  };

  fireEvent.click(within(banner).getByRole("button", { name: "Keep mine" }));
  const kept = await failure("Couldn't keep your version.");
  expectNew(kept, "keep diagnostic (os error 32)");

  fireEvent.click(within(banner).getByRole("button", { name: "Reload" }));
  const reloaded = await failure("Could not reload this file.");
  expect(reloaded).not.toBe(kept);
  expect(kept).not.toBeInTheDocument();
  expectNew(reloaded, "reload diagnostic (os error 32)");

  // A retry that fails again is a new failure as well.
  fireEvent.click(within(banner).getByRole("button", { name: "Reload" }));
  await waitFor(() => expect(reloaded).not.toBeInTheDocument());
  const retried = await failure("Could not reload this file.");
  expectNew(retried, "retry diagnostic (os error 32)");
  expect(screen.getAllByRole("alert")).toEqual([retried]);
  expect(readyEditor().content).toBe("// mine");
});

describe("a File that changed on disk under unsaved edits", () => {
  it("Reload replaces the buffer with the File on disk", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "mine\n");
    await changeOnDisk(file, "theirs\n");
    expect(readyEditor().document.conflict?.kind).toBe("external-change");
    expect(tabOf(file).status).toBe("failed");

    expect(await store().discardActiveEditor()).toBe(true);

    expect(readyEditor()).toMatchObject({ content: "theirs\n" });
    expect(readyEditor().document.conflict).toBeNull();
    expect(tabOf(file)).toMatchObject({ dirty: false, status: undefined });
    expect(await diskText(file)).toBe("theirs\n");
  });

  it("Keep mine lets the next save write the buffer over the change", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "mine\n");
    await changeOnDisk(file, "theirs\n");
    expect(await store().saveActiveEditor()).toBe(false);
    expect(await diskText(file)).toBe("theirs\n");

    expect(await keepActiveEditorBuffer(activeFile())).toBe(true);
    expect(readyEditor().document.conflict).toBeNull();
    expect(readyEditor()).toMatchObject({ content: "mine\n" });
    expect(tabOf(file)).toMatchObject({ dirty: true, status: undefined });

    expect(await store().saveActiveEditor()).toBe(true);
    expect(await diskText(file)).toBe("mine\n");
    expect(tabOf(file).dirty).toBe(false);
  });

  it("keeps the newest edits when disk comes to match an older snapshot", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "first\n");
    await store().flushActiveEditor();
    store().updateEditorContent("second\n");
    await changeOnDisk(file, "first\n");

    expect(readyEditor()).toMatchObject({ content: "second\n" });
    expect((await editor.openEditorDocument(file)).buffer.content).toBe(
      "second\n",
    );
    await keepActiveEditorBuffer(activeFile());
    expect(await store().saveActiveEditor()).toBe(true);
    expect(await diskText(file)).toBe("second\n");
  });

  it("says when unsaved edits could not be stored before the read", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "mine\n");
    const snapshot = vi
      .spyOn(editor, "snapshotEditorBuffer")
      .mockRejectedValue(new Error("the disk is full"));
    try {
      await changeOnDisk(file, "theirs\n");
      expect(snapshot).toHaveBeenCalled();
    } finally {
      snapshot.mockRestore();
    }

    expect(readyEditor()).toMatchObject({
      content: "mine\n",
      message: null,
      unstored: "the disk is full",
    });
    expect(readyEditor().document.conflict?.kind).toBe("external-change");
    expect(readyEditor().revision).toBeGreaterThan(
      readyEditor().persistedRevision,
    );
    render(
      createElement(ActiveFileNotices, {
        document: readyEditor().document,
        editable: true,
      }),
    );
    // Two problems, each said once: the disk change warns, the lost copy alerts.
    const conflict = await screen.findByRole("group", {
      name: "External change",
    });
    expect(conflict).toHaveTextContent("This file changed outside Sage.");
    const [recovery, ...rest] = screen.getAllByRole("alert");
    expect(rest).toEqual([]);
    expect(recovery).toHaveTextContent(
      "Your unsaved changes could not be stored for recovery.",
    );
    expect(screen.queryByText(/the disk is full/)).toBeNull();
  });

  it("still warns that edits are unprotected when disk moved on before the first copy", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "mine\n");
    const snapshot = vi
      .spyOn(editor, "snapshotEditorBuffer")
      .mockRejectedValue(
        new Error(
          "invalid request: snapshot base no longer matches disk and no durable buffer exists",
        ),
      );
    try {
      await changeOnDisk(file, "theirs\n");
      expect(snapshot).toHaveBeenCalled();
    } finally {
      snapshot.mockRestore();
    }

    expect(readyEditor().document.conflict?.kind).toBe("external-change");
    // No durable buffer exists, so the edits live only in this window.
    expect(readyEditor()).toMatchObject({ content: "mine\n", message: null });
    expect(readyEditor().unstored).toMatch(/no durable buffer exists/);
    const { container } = render(
      createElement(ActiveFileNotices, {
        document: readyEditor().document,
        editable: true,
      }),
    );
    await screen.findByRole("group", { name: "External change" });
    expect(
      [...container.querySelectorAll("[data-notice-identity]")].map(
        (node) => node.getAttribute("data-notice-identity")?.split(":")[0],
      ),
    ).toEqual(["file-conflict", "file-recovery"]);
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Your unsaved changes could not be stored for recovery.",
    );
  });

  it("names a refused save plainly, then lets the disk change explain itself", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "mine\n");
    const save = vi
      .spyOn(editor, "saveEditorDocument")
      .mockRejectedValue(
        new Error(
          "filesystem operation failed: Access is denied. (os error 5)",
        ),
      );
    try {
      expect(await store().saveActiveEditor()).toBe(false);
    } finally {
      save.mockRestore();
    }
    const refused =
      "Couldn't save: the file is read-only or you don't have permission.";
    expect(readyEditor().message).toBe(refused);
    expect(store().error).toBe(refused);
    expect(tabOf(file).dirty).toBe(true);
    render(
      createElement(ActiveFileNotices, {
        document: readyEditor().document,
        editable: true,
      }),
    );
    expect(screen.getByRole("alert")).toHaveTextContent(refused);
    cleanup();

    store().updateEditorContent("mine, more\n");
    await changeOnDisk(file, "theirs\n");

    expect(readyEditor().document.conflict?.kind).toBe("external-change");
    expect(readyEditor()).toMatchObject({
      content: "mine, more\n",
      message: null,
    });
    expect(readyEditor().unstored).toBeUndefined();
    const { container } = render(
      createElement(ActiveFileNotices, {
        document: readyEditor().document,
        editable: true,
      }),
    );
    await screen.findByRole("group", { name: "External change" });
    expect(container.querySelectorAll("[data-notice-identity]")).toHaveLength(
      1,
    );
    expect(screen.queryByText(refused)).toBeNull();
    cleanup();
    expect(await diskText(file)).toBe("theirs\n");
  });

  it("Keep mine is refused if disk changed again since the banner", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "mine\n");
    await changeOnDisk(file, "first\n");
    browserEditor.changeOnDisk(file, "second\n");

    expect(await keepActiveEditorBuffer(activeFile())).toBe(false);
    expect(readyEditor()).toMatchObject({ content: "mine\n", saving: false });
    expect(readyEditor().document.conflict?.kind).toBe("external-change");
    expect(tabOf(file).status).toBe("failed");
    expect(await diskText(file)).toBe("second\n");

    expect(await keepActiveEditorBuffer(activeFile())).toBe(true);
    expect(await store().saveActiveEditor()).toBe(true);
    expect(await diskText(file)).toBe("mine\n");
  });

  it("Keep mine on a deleted File creates it again on save", async () => {
    const file = browserRef("src/workbench/Workbench.tsx");
    const listing = () =>
      browserDirectories
        .get(resourceKey(browserRef("src/workbench")))!
        .entries.map((entry) => entry.name);
    openTabs(file);
    await edit(file, "kept\n");
    await changeOnDisk(file, null);
    expect(readyEditor().document.conflict?.kind).toBe("deleted");
    expect(listing()).not.toContain("Workbench.tsx");

    expect(await keepActiveEditorBuffer(activeFile())).toBe(true);
    expect(readyEditor().document.conflict).toBeNull();
    store().updateEditorContent("kept, edited\n");
    await store().flushActiveEditor();
    useWorkbenchStore.setState({ activeEditor: null });
    await store().loadEditor(file);
    expect(readyEditor()).toMatchObject({ content: "kept, edited\n" });

    expect(await store().saveActiveEditor()).toBe(true);
    expect(await diskText(file)).toBe("kept, edited\n");
    expect(listing()).toContain("Workbench.tsx");
    expect(tabOf(file).dirty).toBe(false);
  });

  it.each([
    ["with unsaved edits", "mine\n"],
    ["with no edits", null],
  ])(
    "stays deleted when another notice follows the deletion, %s",
    async (_, edits) => {
      const file = nextFile();
      openTabs(file);
      await store().loadEditor(file);
      if (edits) store().updateEditorContent(edits);
      await changeOnDisk(file, null);
      expect(readyEditor().document.conflict?.kind).toBe("deleted");

      // Windows ends the watch of a deleted folder with a further notice.
      await applyEditorExternalWatchNotice(
        { resource: file, generation: 1, kind: "changed" },
        bridge,
        editor,
      );

      expect(readyEditor().document.conflict?.kind).toBe("deleted");
      expect(tabOf(file).status).toBe("failed");
      render(
        createElement(ActiveFileNotices, {
          document: readyEditor().document,
          editable: true,
        }),
      );
      expect(
        await screen.findByText("This file was deleted outside Sage."),
      ).toBeVisible();
      expect(screen.queryByRole("button", { name: "Reload" })).toBeNull();
      expect(screen.getByRole("button", { name: "Close" })).toBeTruthy();
      cleanup();
    },
  );

  it("a kept deleted File stays kept when another notice follows", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "kept\n");
    await changeOnDisk(file, null);
    expect(await keepActiveEditorBuffer(activeFile())).toBe(true);

    await applyEditorExternalWatchNotice(
      { resource: file, generation: 1, kind: "changed" },
      bridge,
      editor,
    );

    expect(readyEditor().document.conflict).toBeNull();
    expect(readyEditor()).toMatchObject({ content: "kept\n" });
  });

  it("shows why Keep mine failed over the banner", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "mine\n");
    await changeOnDisk(file, "theirs\n");
    const rebase = vi
      .spyOn(editor, "rebaseEditorBuffer")
      .mockRejectedValue(
        new Error("invalid request: files cannot be created inside .git"),
      );
    try {
      expect(await keepActiveEditorBuffer(activeFile())).toBe(false);
    } finally {
      rebase.mockRestore();
    }

    const failed =
      "Couldn't keep your version: Sage doesn't create files there (inside protected folders such as .git, or through a link).";
    expect(store().error).toBe(failed);
    expect(readyEditor()).toMatchObject({ saving: false, content: "mine\n" });
    render(
      createElement(ActiveFileNotices, {
        document: readyEditor().document,
        editable: true,
      }),
    );
    const alerts = screen
      .getAllByRole("alert")
      .map((alert) => alert.textContent);
    expect(alerts.some((text) => text?.includes(failed))).toBe(true);
    expect(
      await screen.findByText("This file changed outside Sage."),
    ).toBeVisible();
  });

  it("Keep mine on a deleted File that came back shows it as changed", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "mine\n");
    await changeOnDisk(file, null);
    browserEditor.changeOnDisk(file, "theirs\n");

    expect(await keepActiveEditorBuffer(activeFile())).toBe(false);
    expect(readyEditor().document.conflict?.kind).toBe("external-change");
    expect(readyEditor()).toMatchObject({ content: "mine\n" });

    expect(await keepActiveEditorBuffer(activeFile())).toBe(true);
    expect(await store().saveActiveEditor()).toBe(true);
    expect(await diskText(file)).toBe("mine\n");
  });

  it("a deleted File that came back is read again: clean reloads, dirty conflicts", async () => {
    const clean = nextFile();
    openTabs(clean);
    await store().loadEditor(clean);
    await changeOnDisk(clean, null);
    await changeOnDisk(clean, "back\n");
    expect(readyEditor()).toMatchObject({ content: "back\n" });
    expect(readyEditor().document.conflict).toBeNull();

    const dirty = nextFile();
    openTabs(dirty);
    await edit(dirty, "mine\n");
    await changeOnDisk(dirty, null);
    await changeOnDisk(dirty, "back\n");
    expect(readyEditor()).toMatchObject({ content: "mine\n" });
    expect(readyEditor().document.conflict?.kind).toBe("external-change");
  });

  it.each([
    ["a recovery copy", true],
    ["edits only in the editor", false],
  ])("Reload of a File gone before its notice keeps %s", async (_, durable) => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "mine\n");
    if (durable) await store().flushActiveEditor();
    browserEditor.changeOnDisk(file, null);

    expect(await reloadActiveEditor(activeFile())).toBe(false);

    expect(readyEditor()).toMatchObject({ content: "mine\n" });
    expect(readyEditor().document.conflict?.kind).toBe("deleted");
    expect(tabOf(file).dirty).toBe(true);
    if (durable) {
      expect((await editor.openEditorDocument(file)).buffer.content).toBe(
        "mine\n",
      );
    }
  });

  it("Keep mine never swaps newer edits for an older recovery copy", async () => {
    const file = nextFile();
    openTabs(file);
    const base = await diskText(file);
    await edit(file, "older\n");
    await store().flushActiveEditor();
    store().updateEditorContent("newest\n");
    await changeOnDisk(file, null);
    browserEditor.changeOnDisk(file, base);

    expect(await keepActiveEditorBuffer(activeFile())).toBe(false);

    expect(readyEditor()).toMatchObject({ content: "newest\n" });
    expect(readyEditor().document.conflict?.kind).toBe("external-change");
    expect(await keepActiveEditorBuffer(activeFile())).toBe(true);
    expect(await store().saveActiveEditor()).toBe(true);
    expect(await diskText(file)).toBe("newest\n");
  });

  it("the banner's Reload, with the File gone before its notice, keeps the edits", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "mine\n");
    await changeOnDisk(file, "theirs\n");
    browserEditor.changeOnDisk(file, null);
    render(
      createElement(ActiveFileNotices, {
        document: readyEditor().document,
        editable: true,
      }),
    );

    fireEvent.click(await screen.findByRole("button", { name: "Reload" }));

    await waitFor(() =>
      expect(readyEditor().document.conflict?.kind).toBe("deleted"),
    );
    expect(readyEditor()).toMatchObject({ content: "mine\n" });
    expect(tabOf(file).dirty).toBe(true);
  });

  it("the banner's Keep mine on a deleted File inside .git says why it refused", async () => {
    const file = browserRef(".git/hooks/post-commit");
    openTabs(file);
    await edit(file, "mine\n");
    await changeOnDisk(file, null);
    render(
      createElement(ActiveFileNotices, {
        document: readyEditor().document,
        editable: true,
      }),
    );

    fireEvent.click(await screen.findByRole("button", { name: "Keep mine" }));

    expect(
      (
        await screen.findByText(
          "Couldn't keep your version: Sage doesn't create files there (inside protected folders such as .git, or through a link).",
        )
      ).closest('[role="alert"]'),
    ).not.toBeNull();
    expect(readyEditor()).toMatchObject({ content: "mine\n", saving: false });
    expect(readyEditor().document.conflict?.kind).toBe("deleted");
  });

  it.each(["Reload", "Keep mine"])(
    "the banner's %s leaves alone a File switched to before it runs",
    async (name) => {
      const [a, b] = [nextFile(), nextFile()];
      openTabs(a, b);
      await edit(a, "a mine\n");
      await store().flushActiveEditor();
      await changeOnDisk(a, "a theirs\n");
      await backgroundBuffer(b, "b mine\n");
      render(
        createElement(ActiveFileNotices, {
          document: readyEditor().document,
          editable: true,
        }),
      );
      const button = await screen.findByRole("button", { name });

      fireEvent.click(button);
      expect(button).toBeDisabled();
      useWorkbenchStore.setState({
        activeTabId: tabOf(b).id,
        activeEditor: null,
      });
      await store().loadEditor(b);
      await waitFor(() =>
        expect(screen.queryByRole("button", { name })).toBeNull(),
      );

      expect(readyEditor()).toMatchObject({ resource: b, content: "b mine\n" });
      expect(tabOf(b).dirty).toBe(true);
      expect((await editor.openEditorDocument(b)).buffer.content).toBe(
        "b mine\n",
      );
      const left = await editor.openEditorDocument(a);
      expect(left.buffer.content).toBe("a mine\n");
      cleanup();
    },
  );

  it("Revert and Keep mine for a File no longer active do nothing", async () => {
    const [a, b] = [nextFile(), nextFile()];
    openTabs(a, b);
    await edit(a, "a mine\n");
    await store().flushActiveEditor();
    await changeOnDisk(a, "a theirs\n");
    await backgroundBuffer(b, "b mine\n");
    await store().activateTab(tabOf(b).id);

    expect(await reloadActiveEditor(a)).toBe(false);
    expect(await keepActiveEditorBuffer(a)).toBe(false);

    expect(readyEditor()).toMatchObject({ resource: b, content: "b mine\n" });
    expect((await editor.openEditorDocument(b)).buffer.content).toBe(
      "b mine\n",
    );
  });

  it("Close on a deleted File leaves no recovery buffer", async () => {
    const file = nextFile();
    openTabs(file);
    await edit(file, "mine\n");
    await store().flushActiveEditor();
    await changeOnDisk(file, null);

    await closeEditorWithoutSaving(tabOf(file).id);

    expect(store().tabs.some((tab) => sameResource(tab.resource, file))).toBe(
      false,
    );
    await expect(async () => editor.openEditorDocument(file)).rejects.toThrow(
      "does not exist",
    );
  });

  it("shows a deleted File's buffer when its background tab is activated", async () => {
    const [front, back] = [nextFile(), nextFile()];
    openTabs(front, back);
    await store().loadEditor(front);
    await backgroundBuffer(back, "mine\n");
    browserEditor.changeOnDisk(back, null);

    await store().activateTab(tabOf(back).id);

    expect(readyEditor()).toMatchObject({ resource: back, content: "mine\n" });
    expect(readyEditor().document.conflict?.kind).toBe("deleted");
    expect(tabOf(back).status).toBe("failed");
  });

  it("shows the conflict when a background tab is activated", async () => {
    const [front, back] = [nextFile(), nextFile()];
    openTabs(front, back);
    await store().loadEditor(front);
    await backgroundBuffer(back, "mine\n");
    browserEditor.changeOnDisk(back, "theirs\n");

    await store().activateTab(tabOf(back).id);

    expect(readyEditor().resource).toEqual(back);
    expect(readyEditor()).toMatchObject({ content: "mine\n" });
    expect(readyEditor().document.conflict?.kind).toBe("external-change");
    expect(tabOf(back).status).toBe("failed");
  });
});

describe("Save All", () => {
  it("announces a second failing run as a new problem", async () => {
    const broken = nextFile();
    openTabs(broken);
    await backgroundBuffer(broken, "broken\n");
    const failing = vi
      .spyOn(editor, "saveEditorDocument")
      .mockRejectedValue(new Error("The disk is full."));
    render(createElement(SaveAllNotice));
    try {
      await act(() => saveAllEditors());
      const first = screen.getByRole("alert");
      expect(first).toHaveAttribute("aria-live", "assertive");

      let refuse!: (error: Error) => void;
      failing.mockImplementation(
        () => new Promise((_, reject) => (refuse = reject)),
      );
      const run = saveAllEditors();
      await waitFor(() => expect(failing).toHaveBeenCalledTimes(2));
      // The earlier report is gone while the new run works.
      expect(store().saveAllReport).toBeNull();
      expect(screen.queryByRole("alert")).toBeNull();
      refuse(new Error("The disk is still full."));
      await act(() => run);
      const second = screen.getByRole("alert");
      expect(second).not.toBe(first);
      expect(second).toHaveAttribute("aria-live", "assertive");
    } finally {
      failing.mockRestore();
      cleanup();
    }
  });

  it("saves every dirty File and reports the one it could not", async () => {
    const [active, background, conflicted] = [
      nextFile(),
      nextFile(),
      nextFile(),
    ];
    openTabs(active, background, conflicted);
    await backgroundBuffer(background, "background\n");
    await backgroundBuffer(conflicted, "conflicted\n");
    browserEditor.changeOnDisk(conflicted, "changed elsewhere\n");
    await edit(active, "active\n");

    const failures = await saveAllEditors();

    expect(failures).toEqual([
      { resource: conflicted, message: CHANGED_ON_DISK },
    ]);
    expect(await diskText(active)).toBe("active\n");
    expect(await diskText(background)).toBe("background\n");
    expect(await diskText(conflicted)).toBe("changed elsewhere\n");
    expect(tabOf(active).dirty).toBe(false);
    expect(tabOf(background).dirty).toBe(false);
    expect(tabOf(conflicted)).toMatchObject({ dirty: true, status: "failed" });
    expect(store().saveAllReport).toEqual({
      projectId: browserSnapshot.project!.id,
      failures,
    });
  });

  it("names why each File failed and forgets the ones saved since", async () => {
    const [deleted, broken] = [nextFile(), nextFile()];
    openTabs(deleted, broken);
    await edit(deleted, "kept\n");
    await changeOnDisk(deleted, null);
    await backgroundBuffer(broken, "broken\n");
    const save = editor.saveEditorDocument;
    const failing = vi
      .spyOn(editor, "saveEditorDocument")
      .mockImplementation((resource) =>
        sameResource(resource, broken)
          ? Promise.reject(new Error("The disk is full."))
          : save(resource),
      );

    const failures = await saveAllEditors();
    failing.mockRestore();

    expect(failures).toEqual([
      { resource: deleted, message: DELETED_ON_DISK },
      { resource: broken, message: "The disk is full." },
    ]);
    expect(tabOf(broken)).toMatchObject({ dirty: true, status: "failed" });

    expect(await keepActiveEditorBuffer(activeFile())).toBe(true);
    expect(await store().saveActiveEditor()).toBe(true);
    render(createElement(SaveAllNotice));
    const notice = screen.getByRole("alert");
    expect(notice.textContent).toContain(
      `could not save 1 file: ${broken.relativePath}.`,
    );
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(notice.textContent).toContain(
      `${broken.relativePath}: The disk is full.`,
    );
    expect(notice.textContent).not.toContain(deleted.relativePath);
    await waitFor(() =>
      expect(store().saveAllReport?.failures).toEqual([
        { resource: broken, message: "The disk is full." },
      ]),
    );

    await store().activateTab(tabOf(broken).id);
    expect(await store().saveActiveEditor()).toBe(true);
    await waitFor(() => expect(store().saveAllReport).toBeNull());
    expect(screen.queryByRole("alert")).toBeNull();

    store().updateEditorContent("broken again\n");
    expect(tabOf(broken).dirty).toBe(true);
    await act(async () => undefined);
    expect(screen.queryByRole("alert")).toBeNull();
  });
});
