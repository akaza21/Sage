import { useEffect, useState } from "react";

import { usePortalHost } from "../ui/usePortalHost";

import { useWorkbenchStore } from "../app/store";
import type { UserTerminalScope } from "../services/userTerminalDesktop";
import { TerminalDockPanel } from "./TerminalDockPanel";
import { forScope } from "./terminalScope";
import type { WorkbenchWindowMode } from "./workbenchWindowMode";
import "./terminal-dock.css";

function selectedScope(
  windowMode: WorkbenchWindowMode,
  pinnedChatId: string | null,
  preferredChatId?: string,
): readonly [UserTerminalScope, number] | null {
  const s = useWorkbenchStore.getState();
  if (!s.project || s.projectTransitioning) return null;
  const next: UserTerminalScope = {
    projectId: s.project.id,
    projectGeneration: String(s.nativeTransitionEpoch),
  };
  if (windowMode !== "editor") {
    const chats = s.tabs.filter((t) => t.kind === "chat");
    const id =
      [s.activeTabId, preferredChatId, pinnedChatId].find((x) =>
        chats.some((t) => t.id === x),
      ) ?? chats[0]?.id;
    if (id) next.chatId = id;
  }
  return [next, s.projectGeneration];
}

export type WorkbenchDockProps = {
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
  const onClose = () => setOpen(false);
  // The dock takes its chat or workspace scope when shown (below), and again
  // after a project, chat, or window-mode change releases it.
  const [owner, setOwner] = useState<
    readonly [UserTerminalScope, number] | null
  >(null);
  const staleMode = owner && !owner[0].chatId !== (windowMode === "editor");
  if (visible && (!owner || staleMode)) {
    const next = selectedScope(windowMode, pinnedChatId);
    if (next || staleMode) setOwner(next);
  }
  useEffect(() => {
    if (!owner) return;
    return useWorkbenchStore.subscribe(() => {
      const next = selectedScope(windowMode, pinnedChatId, owner[0].chatId);
      if (!next || !forScope(next[0], owner[0]) || next[1] !== owner[1]) {
        setOwner(null);
        setOpen(false);
      }
    });
  }, [owner, setOpen, pinnedChatId, windowMode]);
  return portal(
    owner ? (
      <TerminalDockPanel
        key={owner[0].chatId ?? ""}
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
          Open a project first.
        </p>
        <button type="button" onClick={onClose}>
          Close terminal
        </button>
      </section>
    ) : null,
  );
}
