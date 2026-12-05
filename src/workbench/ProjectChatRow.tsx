import { Archive, Columns2 } from "../ui/leanIcons";
import { Pin, PinOff } from "../ui/leanIconNodesLazy";
import { Fragment, memo, type ReactNode, type RefObject } from "react";

import type { AgentRailChat, SessionStatus } from "../domain/workbench";
import { chatDisplayTitle } from "../domain/chatTitle";
import { markChatRead } from "../features/chat/acp/chatReadMarks";
import { sessionRailFinished } from "../features/chat/acp/sessionRail";
import { lazyParts } from "../features/chat/lazyParts";
import { LazyModuleBoundary } from "../ui/LazyModuleBoundary";
import { clearAgentRailUnread } from "./agentRailInteractions";
import {
  archiveRailChatWithUndo,
  markRailChatUnread,
  pinRailChat,
} from "./railChatActions";
import type { AgentRailTrailingState } from "./agentRailStatusView";
import { ProjectChatActionMenu } from "./ProjectChatActionMenu";
import { ProjectChatTrailingState } from "./ProjectChatTrailingState";
import type * as RenameChunk from "./ProjectChatRename";
import type { ChatRowError } from "../app/chatArchiveSlice";
import { chatRowErrorId } from "./chatRowError";
import { openRailChat } from "./heldRailChatOpen";
import type * as DelegatedChunk from "./DelegatedSubthreads";
import { useAgentChatSplitStore } from "./agentChatSplitStore";

const DelegatedPart = lazyParts<
  Pick<typeof DelegatedChunk, "SubthreadRailList">
>(() => import("./DelegatedSubthreads"));
const RenamePart = lazyParts<typeof RenameChunk>(
  () => import("./ProjectChatRename"),
);
const loadChatRowErrorNotice = () => import("./ChatRowErrorNotice");

export interface ProjectChatRowProps {
  tab: AgentRailChat;
  projectId: string;
  selected: boolean;
  flat: boolean;
  recent: boolean;
  renaming: boolean;
  focused: boolean;
  pairedUnfocused: boolean;
  canSplitRow: boolean;
  viewedChatId: string | null;
  activeTabId: string | null;
  status: SessionStatus | undefined;
  trailingState: AgentRailTrailingState | null;
  inlinePill: string;
  approvalLabel: string;
  needsInput: boolean;
  projectTransitioning: boolean;
  archiveDisabled: boolean;
  archiveError: ChatRowError | null;
  actionMenuOpen: boolean;
  subtitle?: ReactNode;
  activeRowRef?: RefObject<HTMLButtonElement | null>;
  onHoverShow: (chatId: string, row: HTMLElement) => void;
  onHoverHide: () => void;
  onActionMenuChange: (chatId: string, open: boolean) => void;
  onStartRename: (chatId: string) => void;
  onCloseRename: (chatId: string) => void;
  onRegisterRenameTrigger: (
    chatId: string,
    node: HTMLButtonElement | null,
  ) => void;
  getRenameTrigger: (chatId: string) => HTMLButtonElement | null;
}

export const ProjectChatRow = memo(function ProjectChatRow({
  tab,
  projectId,
  selected,
  flat,
  recent,
  renaming,
  focused,
  pairedUnfocused,
  canSplitRow,
  viewedChatId,
  activeTabId,
  status,
  trailingState,
  inlinePill,
  approvalLabel,
  needsInput,
  projectTransitioning,
  archiveDisabled,
  archiveError,
  actionMenuOpen,
  subtitle,
  activeRowRef,
  onHoverShow,
  onHoverHide,
  onActionMenuChange,
  onStartRename,
  onCloseRename,
  onRegisterRenameTrigger,
  getRenameTrigger,
}: ProjectChatRowProps) {
  const displayTitle = chatDisplayTitle(tab.title);
  if (renaming) {
    return (
      <RenamePart
        part="ProjectChatRename"
        chatId={tab.id}
        projectId={projectId}
        title={displayTitle}
        onDone={onCloseRename}
      />
    );
  }
  const PinIcon = tab.pinned ? PinOff : Pin;
  const pinAction = tab.pinned ? "Unpin" : "Pin";
  const archive = () =>
    archiveRailChatWithUndo(projectId, tab.id, displayTitle);
  const rowClass = [
    "project-chat-row",
    focused && "project-chat-row--active",
    pairedUnfocused && "project-chat-row--paired",
    !selected && "project-chat-row--foreign",
    flat && "project-chat-row--flat",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <Fragment>
      <div
        className={rowClass}
        onPointerEnter={(event) => onHoverShow(tab.id, event.currentTarget)}
        onPointerLeave={onHoverHide}
        onPointerDown={onHoverHide}
        onContextMenu={(event) => {
          if (projectTransitioning) return;
          event.preventDefault();
          onActionMenuChange(tab.id, true);
        }}
      >
        <button
          className={
            focused ? "project-chat project-chat--active" : "project-chat"
          }
          type="button"
          ref={focused ? activeRowRef : undefined}
          aria-label={`${recent ? "Open recent chat" : "Open chat"} ${displayTitle}${tab.pinned ? ", pinned" : ""}${approvalLabel ? `, ${approvalLabel}` : ""}`}
          aria-description={
            pairedUnfocused ? "Visible in split pane" : undefined
          }
          data-chat-id={tab.id}
          aria-current={focused ? "page" : undefined}
          onClick={() => {
            onHoverHide();
            clearAgentRailUnread(tab.id);
            if (selected && sessionRailFinished(status))
              markChatRead(tab.id, tab.finishedAt ?? 0);
            if (selected)
              useAgentChatSplitStore
                .getState()
                .replaceFocusedSlot(projectId, viewedChatId, tab.id);
            void openRailChat(projectId, tab.id);
          }}
        >
          <span className="project-chat__copy">
            <span className="project-chat__title">
              <span className="project-chat__title-label">{displayTitle}</span>
              {pairedUnfocused ? (
                <Columns2
                  className="project-chat__paired"
                  size={12}
                  aria-hidden="true"
                />
              ) : null}
              {tab.pinned ? (
                <Pin
                  className="project-chat__pinned"
                  size={10}
                  aria-hidden="true"
                />
              ) : null}
              {inlinePill ? (
                <span className="rail-pill rail-pill--approval">
                  {inlinePill}
                </span>
              ) : null}
            </span>
            {subtitle}
          </span>
        </button>
        <div className="project-chat__trailing">
          <ProjectChatTrailingState
            awaitingApproval={Boolean(inlinePill)}
            needsInput={needsInput}
            focused={focused}
            state={trailingState}
            updatedAt={tab.updatedAt}
          />
          <div className="project-chat__quick-actions">
            {canSplitRow ? (
              <button
                type="button"
                aria-label={`Open ${displayTitle} to the side`}
                data-tooltip="Open to the side"
                onClick={() => {
                  onHoverHide();
                  useAgentChatSplitStore
                    .getState()
                    .openChatToSide(projectId, viewedChatId, tab.id);
                }}
              >
                <Columns2 size={14} aria-hidden="true" />
              </button>
            ) : null}
            <button
              type="button"
              aria-label={`${pinAction} ${displayTitle}`}
              data-tooltip={`${pinAction} chat`}
              disabled={projectTransitioning}
              onClick={() => pinRailChat(projectId, tab.id)}
            >
              <PinIcon size={14} aria-hidden="true" />
            </button>
            <button
              type="button"
              aria-label={`Archive ${displayTitle}`}
              aria-describedby={
                archiveError ? chatRowErrorId(projectId, tab.id) : undefined
              }
              data-tooltip="Archive chat"
              disabled={archiveDisabled}
              onClick={archive}
            >
              <Archive size={14} aria-hidden="true" />
            </button>
          </div>
          <ProjectChatActionMenu
            chatId={tab.id}
            projectId={projectId}
            chatTitle={displayTitle}
            pinned={tab.pinned}
            open={actionMenuOpen}
            disabled={projectTransitioning}
            archiveDisabled={archiveDisabled}
            onOpenChange={(open) => onActionMenuChange(tab.id, open)}
            onRename={() => onStartRename(tab.id)}
            onMarkUnread={
              sessionRailFinished(status)
                ? () => markRailChatUnread(tab.id)
                : undefined
            }
            onArchive={archive}
            triggerRef={(node) => onRegisterRenameTrigger(tab.id, node)}
          />
        </div>
      </div>
      {!recent && selected ? (
        <DelegatedPart
          part="SubthreadRailList"
          projectId={projectId}
          parentChatId={tab.id}
          activeTabId={activeTabId}
        />
      ) : null}
      {archiveError ? (
        <LazyModuleBoundary
          load={loadChatRowErrorNotice}
          label="Chat error"
          fallback={null}
          render={(Notice) => (
            <Notice
              error={archiveError}
              focusAfterDismiss={() => getRenameTrigger(tab.id)}
            />
          )}
        />
      ) : null}
    </Fragment>
  );
});
