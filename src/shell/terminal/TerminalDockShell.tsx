import { useEffect, useState } from "react";

import { usePortalHost } from "../../ui/usePortalHost";

import { readWorkbenchNavigationSnapshot } from "../../app/workbenchReads";
import { subscribeWorkbenchChanges } from "../state/selectors";
import type { UserTerminalScope } from "../../services/userTerminalDesktop";
import { forScope, TerminalDockPanel } from "./TerminalDockPanel";
import type { WorkbenchWindowMode } from "../../shared/state/workbenchWindowMode";
import "./terminal-dock.css";

function selectedScope(
  windowMode: WorkbenchWindowMode,
  pinnedChatId: string | null,
  preferredChatId?: string,
): readonly [UserTerminalScope, number] | null {
  const s = readWorkbenchNavigationSnapshot();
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

type ModeOwner = readonly [UserTerminalScope, number];
type ModeOwners = Partial<Record<WorkbenchWindowMode, ModeOwner>>;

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
  // Keep each mode's dock panel alive across Agent<->Editor switches so xterm
  // instances and scrollback survive without remounting; reparenting happens
  // via usePortalHost above.
  const [owners, setOwners] = useState<ModeOwners>({});
  const currentOwner = owners[windowMode] ?? null;
  if (visible && !currentOwner) {
    const next = selectedScope(windowMode, pinnedChatId);
    if (next) {
      setOwners((prev) =>
        prev[windowMode] ? prev : { ...prev, [windowMode]: next },
      );
    }
  }
  const hasAnyOwner = Boolean(owners.agent || owners.editor);
  useEffect(() => {
    if (!hasAnyOwner) return;
    return subscribeWorkbenchChanges(() => {
      let currentInvalidated = false;
      setOwners((prev) => {
        let changed = false;
        const updated: ModeOwners = { ...prev };
        for (const mode of ["agent", "editor"] as const) {
          const entry = prev[mode];
          if (!entry) continue;
          const next = selectedScope(mode, pinnedChatId, entry[0].chatId);
          if (!next || !forScope(next[0], entry[0]) || next[1] !== entry[1]) {
            delete updated[mode];
            changed = true;
            if (mode === windowMode) currentInvalidated = true;
          }
        }
        return changed ? updated : prev;
      });
      if (currentInvalidated) setOpen(false);
    });
  }, [hasAnyOwner, setOpen, pinnedChatId, windowMode]);
  const entries = (["agent", "editor"] as const)
    .map((mode) => [mode, owners[mode]] as const)
    .filter((entry): entry is readonly [WorkbenchWindowMode, ModeOwner] =>
      Boolean(entry[1]),
    );
  return portal(
    <>
      {entries.map(([mode, [scope]]) => (
        <TerminalDockPanel
          key={`${mode}:${scope.chatId ?? ""}`}
          scope={scope}
          onClose={onClose}
          inert={inert || mode !== windowMode}
          visible={visible && mode === windowMode}
          open={open}
        />
      ))}
      {!currentOwner && visible ? (
        <section className="terminal-dock" aria-label="Terminal" inert={inert}>
          <div className="terminal-dock__header">Terminal</div>
          <p className="terminal-dock__message" role="status">
            Open a project first.
          </p>
          <button type="button" onClick={onClose}>
            Close terminal
          </button>
        </section>
      ) : null}
    </>,
  );
}
