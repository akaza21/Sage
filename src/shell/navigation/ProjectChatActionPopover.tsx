import {
  Archive,
  ArrowLeft,
  ArrowRightLeft,
  Columns2,
  Folder,
  Laptop,
  Pencil,
  X,
} from "../../ui/leanIcons";
import {
  CircleDot,
  FolderInput,
  Pin,
  PinOff,
} from "../../ui/leanIconNodesLazy";
import { useState, type RefObject } from "react";
import { MenuPopover } from "../../ui/MenuPopover";
import { useWorkbenchStore } from "../../app/store";
import { useSplitMenuState } from "./railChatActions";
import { agentChatMoveDestinations } from "./agentChatRail";
import { ChatHandoffControl } from "../../features/chat/lazy/handoffControlPart";
import type { AgentSessionChrome } from "../../app/chat/agentChatOwner";
export function ProjectChatActionPopover({
  chatId,
  projectId,
  chatTitle,
  pinned,
  open,
  archiveDisabled,
  onOpenChange,
  onRename,
  onArchive,
  onMarkUnread,
  sessionChrome,
  triggerRole,
  menuId,
  openingFocus,
  localTriggerRef,
}: ProjectChatMenuProps & {
  menuId: string;
  openingFocus: "first" | "last";
  localTriggerRef: RefObject<HTMLButtonElement | null>;
}) {
  const [moving, setMoving] = useState(false);
  const scope = [chatId, projectId, open].join("\u0000");
  const [previousScope, setPreviousScope] = useState(scope);
  if (previousScope !== scope) {
    setPreviousScope(scope);
    setMoving(false);
  }
  const split = useSplitMenuState(projectId, chatId);
  const projects = useWorkbenchStore((state) =>
    open && moving ? state.projects : null,
  );
  const destinations = projects
    ? agentChatMoveDestinations(projects, projectId)
    : [];
  const closeAndRestoreFocus = () => {
    setMoving(false);
    localTriggerRef.current?.focus();
    onOpenChange(false);
  };

  const completeAction = (action: () => void) => {
    closeAndRestoreFocus();
    action();
  };

  return (
    <MenuPopover
      id={menuId}
      open={open}
      ariaLabel={`Actions for ${chatTitle}`}
      className="project-chat-actions__menu"
      focusKey={moving}
      initialFocus={openingFocus}
      triggerRef={localTriggerRef}
      portalTarget={triggerRole ? "closest-popover" : "document"}
      keepMounted={Boolean(sessionChrome)}
      onDismiss={() => {
        setMoving(false);
        onOpenChange(false);
      }}
    >
      {moving ? (
        <>
          <button
            className="menu-item"
            type="button"
            role="menuitem"
            onClick={() => setMoving(false)}
          >
            <ArrowLeft size={14} aria-hidden="true" />
            <span>Back</span>
          </button>
          <div className="menu-group-label">Move to project</div>
          {destinations.length === 0 ? (
            <p className="menu-empty">No other project available.</p>
          ) : (
            destinations.map((destination) => (
              <button
                key={destination.id}
                className="menu-item"
                type="button"
                role="menuitem"
                aria-label={`Move chat to ${destination.name}`}
                onClick={() =>
                  completeAction(() => {
                    void useWorkbenchStore
                      .getState()
                      .moveChat(chatId, destination.id, projectId);
                  })
                }
              >
                {destination.kind === "local" ? (
                  <Laptop size={14} aria-hidden="true" />
                ) : (
                  <Folder size={14} aria-hidden="true" />
                )}
                <span>{destination.name}</span>
              </button>
            ))
          )}
        </>
      ) : (
        <>
          {sessionChrome ? (
            <>
              <ChatHandoffControl
                acpPage={sessionChrome.acpPage}
                messages={sessionChrome.messages}
                busy={sessionChrome.busy}
                onCommitted={() =>
                  sessionChrome.actions.current.focusComposer()
                }
                menuItem
                returnFocusRef={localTriggerRef}
                onOpen={() => {
                  onOpenChange(false);
                }}
              />
              {sessionChrome.canCloseSession ? (
                <button
                  className="menu-item"
                  type="button"
                  role="menuitem"
                  disabled={sessionChrome.busy}
                  onClick={() =>
                    completeAction(() =>
                      sessionChrome.actions.current.closeSession(),
                    )
                  }
                >
                  <ArrowRightLeft size={14} aria-hidden="true" />
                  <span>Close session</span>
                </button>
              ) : null}
              {sessionChrome.canEndSession ? (
                <button
                  className="menu-item"
                  type="button"
                  role="menuitem"
                  disabled={sessionChrome.busy}
                  onClick={() =>
                    completeAction(() =>
                      sessionChrome.actions.current.endSession(),
                    )
                  }
                >
                  <ArrowRightLeft size={14} aria-hidden="true" />
                  <span>End session</span>
                </button>
              ) : null}
            </>
          ) : null}
          <button
            className="menu-item"
            type="button"
            role="menuitem"
            disabled={split.disabled}
            title={split.title}
            onClick={() => completeAction(split.run)}
          >
            {split.inSplit ? (
              <X size={14} aria-hidden="true" />
            ) : (
              <Columns2 size={14} aria-hidden="true" />
            )}
            <span>{split.label}</span>
          </button>
          <button
            className="menu-item"
            type="button"
            role="menuitem"
            onClick={() =>
              completeAction(() => {
                void useWorkbenchStore.getState().pinChat(chatId, projectId);
              })
            }
          >
            {pinned ? (
              <PinOff size={14} aria-hidden="true" />
            ) : (
              <Pin size={14} aria-hidden="true" />
            )}
            <span>{pinned ? "Unpin chat" : "Pin chat"}</span>
          </button>
          <button
            className="menu-item"
            type="button"
            role="menuitem"
            onClick={() => setMoving(true)}
          >
            <FolderInput size={14} aria-hidden="true" />
            <span>Move to project</span>
          </button>
          <button
            className="menu-item"
            type="button"
            role="menuitem"
            onClick={() => {
              onOpenChange(false);
              onRename();
            }}
          >
            <Pencil size={14} aria-hidden="true" />
            <span>Rename chat</span>
          </button>
          {onMarkUnread ? (
            <button
              className="menu-item"
              type="button"
              role="menuitem"
              onClick={() => completeAction(onMarkUnread)}
            >
              <CircleDot size={14} aria-hidden="true" />
              <span>Mark unread</span>
            </button>
          ) : null}
          <button
            className="menu-item"
            type="button"
            role="menuitem"
            disabled={archiveDisabled}
            onClick={() =>
              completeAction(
                onArchive ??
                  (() => {
                    void useWorkbenchStore
                      .getState()
                      .archiveChat(chatId, projectId, "row");
                  }),
              )
            }
          >
            <Archive size={14} aria-hidden="true" />
            <span>Archive chat</span>
          </button>
        </>
      )}
    </MenuPopover>
  );
}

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
