import {
  dispatchOpenNewChatDraft,
  useProjectTransitioning,
} from "../../app/workbenchReads";
import { useRef } from "react";
import { AgentIconRail } from "./AgentIconRail";
import { ChatSearchGate } from "./LeftSidebar";
import { SquarePen } from "../../ui/leanIcons";

/** The rail alone, while the toggle hides the panel; a rail item brings the
 *  panel back on that item's list. */
export function AgentCollapsedNavigation({
  inert,
  onExpand,
  railRef,
}: {
  inert: boolean;
  onExpand: () => void;
  railRef?: (node: HTMLElement | null) => void;
}) {
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  return (
    <aside
      ref={railRef}
      className="project-sidebar"
      aria-label="Projects and chats"
      inert={inert}
      aria-hidden={inert || undefined}
    >
      <ChatSearchGate triggerRef={triggerRef} />
      <AgentIconRail inert={inert} onShow={onExpand} />
    </aside>
  );
}

export function AgentNewChatButton() {
  const transitioning = useProjectTransitioning();
  return (
    <button
      className="agent-task-header__pencil"
      type="button"
      aria-label="New chat"
      data-tooltip=""
      disabled={transitioning}
      onClick={() => void dispatchOpenNewChatDraft(null)}
    >
      <SquarePen size={15} aria-hidden="true" />
    </button>
  );
}
