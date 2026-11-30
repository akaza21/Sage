import { useCallback, useEffect, useState } from "react";

import { usePortalHost } from "../ui/usePortalHost";

import { useWorkbenchStore } from "../app/store";
import type { UserTerminalScope } from "../services/userTerminalDesktop";
import { TerminalDockPanel } from "./TerminalDockPanel";
import { forScope } from "./terminalScope";
import {
  firstChatTabId,
  type WorkbenchWindowMode,
} from "./workbenchWindowMode";
import "./terminal-dock.css";

function selectedScope(
  windowMode: WorkbenchWindowMode,
  pinnedChatId: string | null,
  preferredChatId?: string,
): UserTerminalScope | null {
  const state = useWorkbenchStore.getState();
  if (!state.project || state.projectTransitioning) return null;
  const next: UserTerminalScope = {
    projectId: state.project.id,
    projectGeneration: String(state.nativeTransitionEpoch),
  };
  if (windowMode !== "editor") {
    const chatId =
      [state.activeTabId, preferredChatId, pinnedChatId].find((id) =>
        state.tabs.some((tab) => tab.kind === "chat" && tab.id === id),
      ) ?? firstChatTabId(state.tabs);
    if (chatId) next.chatId = chatId;
  }
  return next;
}

type WorkbenchDockProps = {
  inert?: boolean;
  setOpen: (open: boolean) => void;
  pinnedChatId: string | null;
  windowMode?: WorkbenchWindowMode;
  visible: boolean;
  open: boolean;
};

export default function TerminalDockForWorkbench({
  container,
  inert,
  setOpen,
  pinnedChatId,
  windowMode = "agent",
  visible,
  open,
}: WorkbenchDockProps & { container: HTMLElement | null }) {
  const { portal } = usePortalHost(container);
  const onClose = useCallback(() => setOpen(false), [setOpen]);
  // The dock takes its chat or workspace scope when shown (below), and again
  // after a project, chat, or window-mode change releases it.
  const [[scope, uiProjectGeneration], setOwner] = useState<
    readonly [UserTerminalScope | null, number]
  >([null, 0]);
  const staleMode = scope && !scope.chatId !== (windowMode === "editor");
  if (visible && (!scope || staleMode)) {
    const next = selectedScope(windowMode, pinnedChatId);
    if (next || staleMode)
      setOwner([next, useWorkbenchStore.getState().projectGeneration]);
  }
  useEffect(() => {
    if (!scope) return;
    return useWorkbenchStore.subscribe(() => {
      if (
        !forScope(
          selectedScope(windowMode, pinnedChatId, scope.chatId),
          scope,
        ) ||
        useWorkbenchStore.getState().projectGeneration !== uiProjectGeneration
      ) {
        setOwner([null, 0]);
        onClose();
      }
    });
  }, [scope, onClose, pinnedChatId, windowMode, uiProjectGeneration]);
  return portal(
    scope ? (
      <TerminalDockPanel
        key={scope.chatId}
        scope={scope}
        onClose={onClose}
        inert={inert}
        visible={visible}
        open={open}
      />
    ) : visible ? (
      <section className="terminal-dock" aria-label="Terminal" inert={inert}>
        <div className="terminal-dock__header">Terminal</div>
        <p className="terminal-dock__message" role="status">
          Open a project first.
        </p>
        <button type="button" onClick={onClose}>
          Close terminal
        </button>
      </section>
    ) : null,
  );
}
