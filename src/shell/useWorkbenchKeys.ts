import type { Dispatch, SetStateAction } from "react";
import { createElement, useEffect, useEffectEvent, useState } from "react";
import { DISCONNECTED_TERMINAL } from "./useRepositoryAutoRefresh";
import { isTauriRuntime } from "../ports/nativeInvoke";
import { closeActiveEditor } from "../features/chat";
import { loadEditorConflictActions } from "../features/files";
import {
  dispatchOpenNewChatDraft,
  dispatchOpenSettings,
  dispatchSetSidebarView,
  dispatchToggleSidebar,
  setWorkbenchError,
} from "../app/workbenchReads";
import { errorMessage } from "../domain/errors";
import { keymapBinding, matchesPlatformChord } from "../domain/keymapRegistry";
import { useAgentSettingsState } from "../shared/state/agentSettingsState";
import { requestSettingsPage } from "../shared/state/workbenchSlots";
import {
  closeQuickOpen,
  openCommandPalette,
  openQuickOpen,
} from "../features/quickOpen";
import { usesMetaModifier } from "../ui/shortcutLabel";
import type { WorkbenchWindowMode } from "../shared/state/workbenchWindowMode";

export function useWorkbenchKeys({
  resourceModal,
  windowMode,
  toggleAgentNavigation,
  setWindowMode,
}: {
  resourceModal: boolean;
  windowMode: WorkbenchWindowMode;
  toggleAgentNavigation: () => void;
  setWindowMode: Dispatch<SetStateAction<WorkbenchWindowMode>>;
}) {
  useEffect(() => () => closeQuickOpen(), [windowMode]);
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        resourceModal ||
        event.defaultPrevented ||
        event.isComposing ||
        event.repeat ||
        document.querySelector("dialog[open]")
      )
        return;
      // Platform modifier only: Control+N on macOS is the editor's next line.
      const apple = usesMetaModifier();
      const hit = (id: Parameters<typeof keymapBinding>[0]) =>
        matchesPlatformChord(keymapBinding(id), event, apple);
      if (hit("toggleWindowMode")) {
        event.preventDefault();
        const next: WorkbenchWindowMode =
          windowMode === "agent" ? "editor" : "agent";
        window.dispatchEvent(
          new CustomEvent("sage:switch-window-mode", { detail: next }),
        );
        return;
      }
      if (hit("quickOpen")) {
        event.preventDefault();
        openQuickOpen();
        return;
      }
      if (hit("commandPalette")) {
        event.preventDefault();
        openCommandPalette();
        return;
      }
      if (hit("toggleSidebar")) {
        event.preventDefault();
        if (windowMode === "agent") toggleAgentNavigation();
        else dispatchToggleSidebar();
      }
      if (hit("openSettings")) {
        event.preventDefault();
        if (windowMode === "agent") useAgentSettingsState.getState().open();
        else {
          requestSettingsPage(undefined, { focusSearch: true });
          void dispatchOpenSettings();
        }
      }
      if (windowMode === "editor") {
        const replace = hit("replaceInFiles");
        if (hit("searchFiles") || replace) {
          event.preventDefault();
          dispatchSetSidebarView("search");
          queueMicrotask(() =>
            window.dispatchEvent(
              new CustomEvent("sage:focus-workspace-search", {
                detail: { replace },
              }),
            ),
          );
        }
        if (hit("saveAll")) {
          event.preventDefault();
          void loadEditorConflictActions()
            .then((actions) => actions.saveAllEditors())
            .catch((error: unknown) => setWorkbenchError(errorMessage(error)));
        }
        // A terminal keeps Ctrl+W as its own delete-word: xterm consumes it
        // before it bubbles here, while Cmd+W on macOS closes the editor.
        if (!event.defaultPrevented && hit("closeEditor")) {
          event.preventDefault();
          closeActiveEditor();
        }
      }
      if (hit("newTask")) {
        event.preventDefault();
        useAgentSettingsState.getState().close();
        setWindowMode("agent");
        void dispatchOpenNewChatDraft(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [resourceModal, toggleAgentNavigation, setWindowMode, windowMode]);
}

export function useTerminalDock(blocked: boolean) {
  const [terminal, setTerminal] = useState(DISCONNECTED_TERMINAL);
  const isBlocked = useEffectEvent(() => blocked);
  const native = isTauriRuntime();
  useEffect(() => {
    if (!native) return;
    let cancelled = false;
    let dispose: (() => void) | undefined;
    void import("./terminal/terminalDockCommands").then(
      ({ connectTerminalDock }) => {
        if (!cancelled)
          dispose = connectTerminalDock(() => isBlocked(), setTerminal);
      },
      () => {
        if (!cancelled)
          setTerminal({
            ...DISCONNECTED_TERMINAL,
            controls: createElement(
              "span",
              { role: "status" },
              "Terminal failed to load.",
            ),
          });
      },
    );
    return () => {
      cancelled = true;
      dispose?.();
    };
  }, [native]);
  return terminal;
}
