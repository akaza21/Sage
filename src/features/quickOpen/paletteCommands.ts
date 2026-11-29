import {
  canGoBack,
  canGoForward,
  goBack,
  goForward,
} from "../../app/editorHistory";
import {
  closeActiveEditor,
  isEditorTabKind,
} from "../../app/closeActiveEditor";
import type * as ConflictActions from "../../app/editorConflictActions";
import { useEditorSettingsStore } from "../../app/editorSettingsStore";
import { useWorkbenchStore } from "../../app/store";
import type { SidebarView } from "../../app/store";
import { formatKeymapChords, keymapBinding } from "../../domain/keymapRegistry";
import { errorMessage } from "../../domain/errors";
import { isDeletedOnDisk } from "../files/editorDisk";
import {
  fileSurfaceCommandAvailable,
  runFileSurfaceCommand,
  type FileSurfaceCommand,
} from "../files/fileSurfaceCommandBus";

const runConflictAction = (
  action: (actions: typeof ConflictActions) => Promise<unknown>,
) =>
  void import("../../app/editorConflictActions")
    .then(action)
    .catch((error: unknown) =>
      useWorkbenchStore.setState({ error: errorMessage(error) }),
    );

export interface PaletteCommand {
  id: string;
  label: string;
  shortcut: string | null;
  /** "files" switches Quick Open back to Files instead of running. */
  run: (() => void) | "files";
}

function shortcutOf(id: string, apple: boolean) {
  return formatKeymapChords(keymapBinding(id), apple)[0] ?? null;
}

const emit = (type: string, detail?: string) =>
  window.dispatchEvent(new CustomEvent(type, { detail }));

const FILE_COMMANDS: Array<[FileSurfaceCommand, string]> = [
  ["goToLine", "Go to Line…"],
  ["goToSymbol", "Go to Symbol in File…"],
  ["find", "Find"],
  ["replace", "Replace"],
  ["save", "Save File"],
];

const VIEWS: Array<[SidebarView, string]> = [
  ["explorer", "Show Explorer"],
  ["search", "Show Search"],
  ["sourceControl", "Show Source Control"],
  ["outline", "Show Outline"],
];

export function paletteCommands(apple: boolean): PaletteCommand[] {
  const store = useWorkbenchStore.getState();
  const activeTab = store.tabs.find((tab) => tab.id === store.activeTabId);
  const commands: PaletteCommand[] = [];
  const add = (
    id: string,
    label: string,
    run: PaletteCommand["run"],
    shortcut: string | null = null,
  ) => commands.push({ id, label, shortcut, run });

  add("quickOpen", "Go to File…", "files", shortcutOf("quickOpen", apple));
  for (const [command, label] of FILE_COMMANDS) {
    if (fileSurfaceCommandAvailable(command)) {
      add(
        command,
        label,
        () => void runFileSurfaceCommand(command),
        shortcutOf(command, apple),
      );
    }
  }
  const editor = store.activeEditor;
  if (
    fileSurfaceCommandAvailable("save") &&
    activeTab?.kind === "file" &&
    activeTab.dirty &&
    editor?.phase === "ready" &&
    !isDeletedOnDisk(editor)
  ) {
    add("revert", "Revert File", () =>
      runConflictAction((a) => a.reloadActiveEditor(editor.resource)),
    );
  }
  if (store.tabs.some((tab) => tab.kind === "file" && tab.dirty)) {
    add(
      "saveAll",
      "Save All",
      () => runConflictAction((a) => a.saveAllEditors()),
      shortcutOf("saveAll", apple),
    );
  }
  if (canGoBack()) {
    add(
      "navigateBack",
      "Go Back",
      () => void goBack(),
      shortcutOf("navigateBack", apple),
    );
  }
  if (canGoForward()) {
    add(
      "navigateForward",
      "Go Forward",
      () => void goForward(),
      shortcutOf("navigateForward", apple),
    );
  }
  for (const [view, label] of VIEWS) {
    add(`view.${view}`, label, () => store.setSidebarView(view));
  }
  add(
    "toggleSidebar",
    "Toggle Left Sidebar",
    () => store.toggleSidebar(),
    shortcutOf("toggleSidebar", apple),
  );
  add(
    "toggleTerminal",
    "Toggle Terminal",
    () =>
      void import("../../app/terminalDockStore").then(
        ({ useTerminalDockStore }) => {
          const dock = useTerminalDockStore.getState();
          if (dock.ready) dock.setVisible(!dock.visible);
        },
      ),
    shortcutOf("agent.terminal", apple),
  );
  add(
    "toggleWordWrap",
    "Toggle Word Wrap",
    () => {
      const s = useEditorSettingsStore.getState();
      s.setSettings({ "editor.wordWrap": !s.settings["editor.wordWrap"] });
    },
    apple ? "Option+Z" : "Alt+Z",
  );
  add("switchToAgent", "Switch to Agent Mode", () =>
    emit("sage:switch-window-mode", "agent"),
  );
  if (store.repositories.roots.some((root) => root.state === "repository")) {
    add("switchBranch", "Switch Branch…", () =>
      emit("sage:open-branch-picker"),
    );
  }
  if (activeTab?.kind !== "settings") {
    add(
      "openSettings",
      "Open Settings",
      () => void store.openSettings(),
      shortcutOf("openSettings", apple),
    );
  }
  if (activeTab && isEditorTabKind(activeTab.kind)) {
    add(
      "closeEditor",
      "Close Editor",
      closeActiveEditor,
      shortcutOf("closeEditor", apple),
    );
  }
  return commands;
}

function subsequenceMatch(label: string, word: string): boolean {
  let cursor = 0;
  for (const ch of word) {
    cursor = label.indexOf(ch, cursor);
    if (cursor === -1) return false;
    cursor += 1;
  }
  return true;
}

export function filterCommands(
  commands: readonly PaletteCommand[],
  query: string,
): PaletteCommand[] {
  const words = query.toLowerCase().split(/\s+/u).filter(Boolean);
  if (!words.length) return [...commands];
  const exact: PaletteCommand[] = [];
  const fuzzy: PaletteCommand[] = [];
  for (const cmd of commands) {
    const lower = cmd.label.toLowerCase();
    if (words.every((w) => lower.includes(w))) exact.push(cmd);
    else if (words.every((w) => subsequenceMatch(lower, w))) fuzzy.push(cmd);
  }
  return [...exact, ...fuzzy];
}
