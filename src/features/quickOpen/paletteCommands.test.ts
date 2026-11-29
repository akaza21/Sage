import { afterEach, describe, expect, it, vi } from "vitest";

import { notePlace, resetEditorHistory } from "../../app/editorHistory";
import { useEditorSettingsStore } from "../../app/editorSettingsStore";
import { useWorkbenchStore } from "../../app/store";
import { registerFileSurfaceCommands } from "../files/fileSurfaceCommandBus";
import { filterCommands, paletteCommands } from "./paletteCommands";
import {
  closeQuickOpen,
  openCommandPalette,
  openQuickOpen,
  useQuickOpenStore,
} from "./quickOpenState";

const initialState = useWorkbenchStore.getState();

afterEach(() => {
  resetEditorHistory();
  useWorkbenchStore.setState(initialState, true);
  closeQuickOpen();
});

const labels = () => paletteCommands(false).map((command) => command.label);

describe("palette commands", () => {
  it("offers the File editor's commands only while they would do something", () => {
    expect(labels()).not.toContain("Find");
    const run = vi.fn();
    let previewing = false;
    const unregister = registerFileSurfaceCommands({
      available: (command) => command === "save" || !previewing,
      run,
    });
    try {
      const find = paletteCommands(false).find((item) => item.label === "Find");
      expect(find?.shortcut).toBe("Ctrl+F");
      if (typeof find?.run === "function") find.run();
      expect(run).toHaveBeenCalledWith("find");
      previewing = true;
      expect(labels()).not.toContain("Find");
      expect(labels()).not.toContain("Go to Line…");
      expect(labels()).toContain("Save File");
    } finally {
      unregister();
    }
    expect(labels()).not.toContain("Save File");
  });

  it("offers Go Back only when there is a place to go back to", () => {
    expect(labels()).not.toContain("Go Back");
    useWorkbenchStore.setState({
      project: { id: "project" } as ReturnType<
        typeof useWorkbenchStore.getState
      >["project"],
    });
    const resource = (relativePath: string) => ({ rootId: "r", relativePath });
    notePlace({
      projectId: "project",
      resource: resource("a"),
      line: 1,
      column: 1,
    });
    notePlace({
      projectId: "project",
      resource: resource("b"),
      line: 1,
      column: 1,
    });
    const back = paletteCommands(false).find(
      (item) => item.label === "Go Back",
    );
    expect(back?.shortcut).toBe("Alt+Left");
    expect(labels()).not.toContain("Go Forward");
    expect(
      paletteCommands(true).find((item) => item.label === "Go Back")?.shortcut,
    ).toBe("Ctrl+-");
  });

  it("shows macOS shortcuts on macOS", () => {
    const quickOpen = paletteCommands(true).find(
      (item) => item.id === "quickOpen",
    );
    expect(quickOpen?.shortcut).toBe("Cmd+P");
  });

  it("offers Close Editor only when an editor tab is active", () => {
    expect(labels()).not.toContain("Close Editor");
    useWorkbenchStore.setState({
      tabs: [
        {
          id: "file:a",
          kind: "file",
          title: "a.ts",
          position: 0,
          pinned: false,
          dirty: false,
          resource: { rootId: "root", relativePath: "a.ts" },
        },
      ],
      activeTabId: "file:a",
    });
    expect(labels()).toContain("Close Editor");
  });

  it("leaves out Open Settings while Settings is the active tab", () => {
    expect(labels()).toContain("Open Settings");
    useWorkbenchStore.setState({
      tabs: [
        {
          id: "settings:appearance",
          kind: "settings",
          title: "Settings",
          position: 0,
          pinned: false,
          dirty: false,
        },
      ],
      activeTabId: "settings:appearance",
    });
    expect(labels()).not.toContain("Open Settings");
    expect(labels()).toContain("Close Editor");
  });

  it("matches every typed word, in any order, and supports fuzzy subsequence queries", () => {
    const commands = paletteCommands(false);
    expect(
      filterCommands(commands, "control show").map((item) => item.label),
    ).toEqual(["Show Source Control"]);
    expect(filterCommands(commands, "  ")).toHaveLength(commands.length);
    expect(
      filterCommands(commands, "tglwrap").map((item) => item.label),
    ).toContain("Toggle Word Wrap");
    expect(
      filterCommands(commands, "tglsb").map((item) => item.label),
    ).toContain("Toggle Left Sidebar");
  });

  it("includes workbench layout, word wrap, branch switcher, and agent switch commands", async () => {
    useWorkbenchStore.setState({
      sidebarOpen: true,
      repositories: {
        roots: [
          {
            id: "root-a",
            rootId: "root-a",
            state: "repository",
            branch: "main",
            upstream: null,
            ahead: 0,
            behind: 0,
            branches: ["main", "dev"],
            branchesTruncated: false,
            recentCommits: [],
            recentCommitsTruncated: false,
            remotes: [],
            remotesTruncated: false,
            mergeInProgress: false,
            rebaseInProgress: false,
            cherryPickInProgress: false,
            revertInProgress: false,
            changes: [],
            truncated: false,
            elapsedMs: 1,
            message: null,
          } as never,
        ],
        truncated: false,
        elapsedMs: 1,
      },
    });
    const commands = paletteCommands(false);
    const byLabel = new Map(commands.map((item) => [item.label, item]));

    expect(byLabel.get("Toggle Left Sidebar")?.shortcut).toBe("Ctrl+B");
    expect(byLabel.get("Toggle Word Wrap")?.shortcut).toBe("Alt+Z");
    expect(byLabel.has("Toggle Terminal")).toBe(true);
    expect(byLabel.has("Switch Branch…")).toBe(true);
    expect(byLabel.has("Switch to Agent Mode")).toBe(true);

    const run = (label: string) => {
      const cmd = byLabel.get(label);
      if (typeof cmd?.run === "function") cmd.run();
    };
    run("Toggle Left Sidebar");
    expect(useWorkbenchStore.getState().sidebarOpen).toBe(false);

    const events: string[] = [];
    const onBranch = () => events.push("branch");
    const onMode = (event: Event) =>
      events.push(String((event as CustomEvent).detail));
    window.addEventListener("sage:open-branch-picker", onBranch);
    window.addEventListener("sage:switch-window-mode", onMode);
    try {
      run("Switch Branch…");
      run("Switch to Agent Mode");
      expect(events).toEqual(["branch", "agent"]);

      const initialSettings = useEditorSettingsStore.getState();
      useEditorSettingsStore.setState({
        persistenceReady: true,
        persistenceClosing: false,
        settings: { ...initialSettings.settings, "editor.wordWrap": false },
      });
      try {
        run("Toggle Word Wrap");
        await vi.waitFor(() =>
          expect(
            useEditorSettingsStore.getState().settings["editor.wordWrap"],
          ).toBe(true),
        );
      } finally {
        useEditorSettingsStore.setState(initialSettings, true);
      }
    } finally {
      window.removeEventListener("sage:open-branch-picker", onBranch);
      window.removeEventListener("sage:switch-window-mode", onMode);
    }
  });
});

describe("opening Quick Open", () => {
  it("opens on Files, keeps an open box as it is, and opens commands afresh", () => {
    openQuickOpen();
    const first = useQuickOpenStore.getState();
    expect(first).toMatchObject({ open: true, seed: "" });
    openQuickOpen();
    expect(useQuickOpenStore.getState().opening).toBe(first.opening);
    openCommandPalette();
    expect(useQuickOpenStore.getState()).toMatchObject({
      open: true,
      seed: ">",
      opening: first.opening + 1,
    });
  });
});
