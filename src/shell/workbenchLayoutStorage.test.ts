import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useWorkbenchStore } from "../app/store";
import {
  WORKBENCH_LAYOUT_STORAGE_KEY,
  readWorkbenchLayout,
  resetWorkbenchLayoutCache,
  workbenchLayoutWritesIdle,
  writeWorkbenchLayout,
} from "./workbenchLayoutStorage";
import {
  clearTauriInternals,
  installTauriInternals,
} from "../test/__tests__/tauri";

// The native IPC edge: the layout command Rust answers.
const native = vi.hoisted(() => ({
  writes: [] as unknown[],
  refuse: false,
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (command: string, args?: { layout: unknown }) => {
    if (command !== "set_workbench_layout")
      throw new Error(`unexpected command ${command}`);
    if (native.refuse) throw new Error("disk full");
    native.writes.push(args?.layout);
    return args?.layout;
  },
}));

afterEach(() => {
  localStorage.clear();
});

describe("workbench layout storage", () => {
  it("restores the bounded window mode and single-splitter layout values from WebView storage", () => {
    localStorage.setItem(
      WORKBENCH_LAYOUT_STORAGE_KEY,
      JSON.stringify({
        agentLeftRailWidth: 999,
        agentArtifactWidth: 12,
        editorToolRailWidth: 333,
        agentChatSplitPercent: 61,
        windowMode: "agent",
      }),
    );

    expect(readWorkbenchLayout()).toEqual({
      editorToolRailWidth: 333,
      windowMode: "agent",
    });
  });

  it("falls back to defaults when stored layout is absent or malformed", () => {
    localStorage.setItem(WORKBENCH_LAYOUT_STORAGE_KEY, "{");

    expect(readWorkbenchLayout()).toEqual({
      editorToolRailWidth: 272,
      windowMode: "agent",
    });
  });

  it("falls back to Agent when persisted window mode is invalid", () => {
    localStorage.setItem(
      WORKBENCH_LAYOUT_STORAGE_KEY,
      JSON.stringify({
        editorToolRailWidth: 300,
        agentChatSplitPercent: 55,
        windowMode: "split",
      }),
    );

    expect(readWorkbenchLayout()).toEqual({
      editorToolRailWidth: 300,
      windowMode: "agent",
    });
  });

  it("defaults a fresh profile to Agent and preserves an explicit Editor preference", () => {
    expect(readWorkbenchLayout().windowMode).toBe("agent");
    writeWorkbenchLayout({ windowMode: "editor" });
    expect(readWorkbenchLayout().windowMode).toBe("editor");
  });

  it.each([
    [100, 256],
    [300, 300],
    [999, 456],
  ])(
    "clamps a stored Agent panel width of %i to the 256-456px range",
    (stored, restored) => {
      localStorage.setItem(
        WORKBENCH_LAYOUT_STORAGE_KEY,
        JSON.stringify({ editorToolRailWidth: 300, agentSidebarWidth: stored }),
      );
      expect(readWorkbenchLayout().agentSidebarWidth).toBe(restored);
    },
  );

  it("keeps a dragged Agent panel width beside later editor writes", () => {
    writeWorkbenchLayout({ agentSidebarWidth: 380 });
    writeWorkbenchLayout({ editorToolRailWidth: 310, windowMode: "editor" });
    expect(readWorkbenchLayout()).toEqual({
      editorToolRailWidth: 310,
      windowMode: "editor",
      agentSidebarWidth: 380,
    });
  });

  it("writes only the bounded layout record to WebView storage", () => {
    writeWorkbenchLayout({
      editorToolRailWidth: 300,
      windowMode: "agent",
    });

    expect(
      JSON.parse(localStorage.getItem(WORKBENCH_LAYOUT_STORAGE_KEY)!),
    ).toEqual({
      editorToolRailWidth: 300,
      windowMode: "agent",
    });
  });
});

describe("workbench layout in the native store", () => {
  beforeEach(() => {
    installTauriInternals();
    native.writes = [];
    native.refuse = false;
    resetWorkbenchLayoutCache();
    useWorkbenchStore.setState({ bootstrapWorkbenchLayout: undefined });
  });

  afterEach(async () => {
    await workbenchLayoutWritesIdle();
    clearTauriInternals();
    resetWorkbenchLayoutCache();
  });

  it("paints the layout the bootstrap carried without asking again", async () => {
    useWorkbenchStore.setState({
      bootstrapWorkbenchLayout: {
        editorToolRailWidth: 999,
        windowMode: "editor",
        agentSidebarWidth: 300,
      },
    });
    localStorage.setItem(
      WORKBENCH_LAYOUT_STORAGE_KEY,
      JSON.stringify({ editorToolRailWidth: 210, windowMode: "agent" }),
    );

    expect(readWorkbenchLayout()).toEqual({
      editorToolRailWidth: 420,
      windowMode: "editor",
      agentSidebarWidth: 300,
    });
    writeWorkbenchLayout({ windowMode: "editor" });
    await workbenchLayoutWritesIdle();
    expect(native.writes).toEqual([]);
    expect(localStorage.getItem(WORKBENCH_LAYOUT_STORAGE_KEY)).toBeNull();
  });

  it("carries a WebView-stored layout to the native store once, then drops it", async () => {
    localStorage.setItem(
      WORKBENCH_LAYOUT_STORAGE_KEY,
      JSON.stringify({ editorToolRailWidth: 333, windowMode: "editor" }),
    );

    expect(readWorkbenchLayout()).toEqual({
      editorToolRailWidth: 333,
      windowMode: "editor",
    });
    await workbenchLayoutWritesIdle();
    expect(native.writes).toEqual([
      { editorToolRailWidth: 333, windowMode: "editor" },
    ]);
    expect(localStorage.getItem(WORKBENCH_LAYOUT_STORAGE_KEY)).toBeNull();
  });

  it("keeps a WebView-stored layout when the native store refuses it", async () => {
    native.refuse = true;
    const stored = JSON.stringify({
      editorToolRailWidth: 333,
      windowMode: "editor",
    });
    localStorage.setItem(WORKBENCH_LAYOUT_STORAGE_KEY, stored);

    expect(readWorkbenchLayout().editorToolRailWidth).toBe(333);
    await workbenchLayoutWritesIdle();
    expect(localStorage.getItem(WORKBENCH_LAYOUT_STORAGE_KEY)).toBe(stored);
  });

  it("keeps the right pane open and maximised only together", async () => {
    writeWorkbenchLayout({ agentPaneOpen: true, agentPaneMaximized: true });
    await workbenchLayoutWritesIdle();
    expect(native.writes.at(-1)).toEqual({
      editorToolRailWidth: 272,
      windowMode: "agent",
      agentPaneOpen: true,
      agentPaneMaximized: true,
    });
    writeWorkbenchLayout({ agentPaneOpen: false });
    await workbenchLayoutWritesIdle();
    expect(native.writes.at(-1)).toEqual({
      editorToolRailWidth: 272,
      windowMode: "agent",
    });
  });

  it("stores each change natively and never in WebView storage", async () => {
    expect(readWorkbenchLayout()).toEqual({
      editorToolRailWidth: 272,
      windowMode: "agent",
    });
    writeWorkbenchLayout({ agentSidebarWidth: 999 });
    writeWorkbenchLayout({ windowMode: "editor" });
    await workbenchLayoutWritesIdle();

    expect(readWorkbenchLayout()).toEqual({
      editorToolRailWidth: 272,
      windowMode: "editor",
      agentSidebarWidth: 456,
    });
    expect(native.writes.at(-1)).toEqual({
      editorToolRailWidth: 272,
      windowMode: "editor",
      agentSidebarWidth: 456,
    });
    expect(localStorage.getItem(WORKBENCH_LAYOUT_STORAGE_KEY)).toBeNull();
  });
});
