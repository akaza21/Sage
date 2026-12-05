import { useId, useRef, useState } from "react";
import type { AgentSessionChrome } from "../app/agentChatOwner";
import {
  lazyParts,
  preloadChatHandoffControl,
} from "../features/chat/lazyParts";
import { MoreHorizontal } from "../ui/leanIcons";
import type * as ActionsChunk from "./ProjectChatActionPopover";
// The menu's Hand off item loads with it, so it renders in the menu's first
// commit.
const ActionsPart = lazyParts<typeof ActionsChunk>(() =>
  Promise.all([
    import("./ProjectChatActionPopover"),
    // A failed Hand off chunk must not prevent the rest of the menu loading.
    preloadChatHandoffControl().catch(() => undefined),
  ]).then(([chunk]) => chunk),
);
const preloadRowActions = () =>
  void ActionsPart.preload().catch(() => undefined);
export interface ProjectChatMenuProps {
  chatId: string;
  chatTitle: string;
  pinned: boolean;
  open: boolean;
  disabled: boolean;
  archiveDisabled: boolean;
  projectId: string;
  onOpenChange: (open: boolean) => void;
  onRename: () => void;
  onArchive?: () => void;
  onMarkUnread?: () => void;
  triggerRef?: (node: HTMLButtonElement | null) => void;
  sessionChrome?: AgentSessionChrome | null;
  triggerLabel?: string;
  triggerRole?: "menuitem";
}
export function ProjectChatActionMenu(props: ProjectChatMenuProps) {
  const {
    chatTitle,
    open,
    disabled,
    onOpenChange,
    triggerRef,
    triggerLabel,
    triggerRole,
  } = props;
  const localTriggerRef = useRef<HTMLButtonElement | null>(null);
  const [openingFocus, setOpeningFocus] = useState<"first" | "last" | null>(
    null,
  );
  const menuId = useId();
  return (
    <div className="project-chat-actions">
      <button
        ref={(node) => {
          localTriggerRef.current = node;
          triggerRef?.(node);
        }}
        className="project-chat__actions"
        role={triggerRole}
        type="button"
        aria-label={triggerLabel ?? `Chat actions for ${chatTitle}`}
        aria-controls={menuId}
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={disabled}
        onPointerEnter={preloadRowActions}
        onFocus={preloadRowActions}
        onClick={() => {
          setOpeningFocus("first");
          onOpenChange(!open);
        }}
        onKeyDown={(event) => {
          if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
          event.preventDefault();
          setOpeningFocus(event.key === "ArrowUp" ? "last" : "first");
          onOpenChange(true);
        }}
      >
        <MoreHorizontal size={16} aria-hidden="true" />
      </button>
      {open || (props.sessionChrome && openingFocus) ? (
        <ActionsPart
          part="ProjectChatActionPopover"
          {...props}
          localTriggerRef={localTriggerRef}
          menuId={menuId}
          openingFocus={openingFocus ?? "first"}
        />
      ) : null}
    </div>
  );
}
