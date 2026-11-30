import { useCallback, useEffect, useState } from "react";

import { usePortalHost } from "../ui/usePortalHost";

import { useWorkbenchStore } from "../app/store";
import type { UserTerminalScope } from "../services/userTerminalDesktop";
import { TerminalDockPanel } from "./TerminalDockPanel";
import { forScope } from "./terminalScope";
import { firstChatTabId } from "./workbenchWindowMode";
import "./terminal-dock.css";

function selectedScope(
  pinnedChatId: string | null,
  preferredChatId?: string,
): readonly [UserTerminalScope, number] | null {
  const state = useWorkbenchStore.getState();
  if (!state.project || state.projectTransitioning) return null;
  const chatId =
    [state.activeTabId, preferredChatId, pinnedChatId].find((id) =>
      state.tabs.some((tab) => tab.kind === "chat" && tab.id === id),
    ) ?? firstChatTabId(state.tabs);
  if (!chatId) return null;
  return [
    {
      projectId: state.project.id,
      projectGeneration: String(state.nativeTransitionEpoch),
      chatId,
    },
    state.projectGeneration,
  ];
}

type WorkbenchDockProps = {
  inert?: boolean;
  setOpen: (open: boolean) => void;
  pinnedChatId: string | null;
  visible: boolean;
  open: boolean;
};

export default function TerminalDockForWorkbench({
  container,
  inert,
  setOpen,
  pinnedChatId,
  visible,
  open,
}: WorkbenchDockProps & { container: HTMLElement | null }) {
  const { portal } = usePortalHost(container);
  const onClose = useCallback(() => setOpen(false), [setOpen]);
  // The dock takes its chat's scope when shown (below), and again after a
  // project or chat change released it.
  const [owner, setOwner] = useState<
    readonly [UserTerminalScope, number] | null
  >(null);
  if (visible && !owner) {
    const next = selectedScope(pinnedChatId);
    if (next) setOwner(next);
  }
  useEffect(() => {
    if (!owner) return;
    return useWorkbenchStore.subscribe(() => {
      const next = selectedScope(pinnedChatId, owner[0].chatId);
      if (!next || !forScope(next[0], owner[0]) || next[1] !== owner[1]) {
        setOwner(null);
        onClose();
      }
    });
  }, [owner, onClose, pinnedChatId]);
  return portal(
    owner ? (
      <TerminalDockPanel
        scope={owner[0]}
        onClose={onClose}
        inert={inert}
        visible={visible}
        open={open}
      />
    ) : visible ? (
      <section className="terminal-dock" aria-label="Terminal" inert={inert}>
        <div className="terminal-dock__header">Terminal</div>
        <p className="terminal-dock__message" role="status">
          Open a chat first.
        </p>
        <button type="button" onClick={onClose}>
          Close terminal
        </button>
      </section>
    ) : null,
  );
}
