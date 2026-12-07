import { Archive, Columns2 } from "../../ui/leanIcons";
import { Pin, PinOff } from "../../ui/leanIconNodesLazy";
import { Fragment, memo, type ReactNode, type RefObject } from "react";

import type { AgentRailChat, SessionStatus } from "../../domain/workbench";
import { chatDisplayTitle } from "../../domain/chatTitle";
import { markChatRead } from "../../features/chat/acp/projection/chatReadMarks";
import { sessionRailFinished } from "../../features/chat/acp/controls/sessionRail";
import { lazyParts } from "../../ui/lazyPartsFactory";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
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
import type { ChatRowError } from "../../features/chat/state/chatArchiveSlice";
import { chatRowErrorId } from "./chatRowError";
import { openRailChat } from "./heldRailChatOpen";
import type * as DelegatedChunk from "../agent/DelegatedSubthreads";
import { useAgentChatSplitStore } from "../agent/agentChatSplitStore";

const DelegatedPart = lazyParts<
  Pick<typeof DelegatedChunk, "SubthreadRailList">
>(() => import("../agent/DelegatedSubthreads"));
const RenamePart = lazyParts<typeof RenameChunk>(
  () => import("./ProjectChatRename"),
);
const loadChatRowErrorNotice = () => import("./ChatRowErrorNotice");

interface ProjectChatRowActions {
  hoverShow: (chatId: string, row: HTMLElement) => void;
  hoverHide: () => void;
  actionMenu: (chatId: string, open: boolean) => void;
  startRename: (chatId: string) => void;
  closeRename: (chatId: string) => void;
  regTrigger: (chatId: string, node: HTMLButtonElement | null) => void;
  getTrigger: (chatId: string) => HTMLButtonElement | null;
}

export interface ProjectChatRowProps {
  tab: AgentRailChat;
  projectId: string;
  selected: boolean;
  flat: boolean;
  recent: boolean;
  renaming: boolean;
  focused: boolean;
  paired: boolean;
  canSplit: boolean;
  viewedId: string | null;
  activeId: string | null;
  status: SessionStatus | undefined;
  trailing: AgentRailTrailingState | null;
  approval: string;
  needsInput: boolean;
  transitioning: boolean;
  archiveDisabled: boolean;
  archiveError: ChatRowError | null;
  menuOpen: boolean;
  subtitle?: ReactNode;
  activeRef?: RefObject<HTMLButtonElement | null>;
  actions: ProjectChatRowActions;
}

export const ProjectChatRow = memo(function ProjectChatRow({
  tab,
  projectId,
  selected,
  flat,
  recent,
  renaming,
  focused,
  paired,
  canSplit,
  viewedId,
  activeId,
  status,
  trailing,
  approval,
  needsInput,
  transitioning,
  archiveDisabled,
  archiveError,
  menuOpen,
  subtitle,
  activeRef,
  actions,
}: ProjectChatRowProps) {
  const displayTitle = chatDisplayTitle(tab.title);
  if (renaming) {
    return (
      <RenamePart
        part="ProjectChatRename"
        chatId={tab.id}
        projectId={projectId}
        title={displayTitle}
        onDone={actions.closeRename}
      />
    );
  }
  const inlinePill = needsInput ? "" : approval;
  const PinIcon = tab.pinned ? PinOff : Pin;
  const pinAction = tab.pinned ? "Unpin" : "Pin";
  const archive = () =>
    archiveRailChatWithUndo(projectId, tab.id, displayTitle);
  const rowClass = [
    "project-chat-row",
    focused && "project-chat-row--active",
    paired && "project-chat-row--paired",
    !selected && "project-chat-row--foreign",
    flat && "project-chat-row--flat",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <Fragment>
      <div
        className={rowClass}
        onPointerEnter={(event) =>
          actions.hoverShow(tab.id, event.currentTarget)
        }
        onPointerLeave={actions.hoverHide}
        onPointerDown={actions.hoverHide}
        onContextMenu={(event) => {
          if (transitioning) return;
          event.preventDefault();
          actions.actionMenu(tab.id, true);
        }}
      >
        <button
          className={
            focused ? "project-chat project-chat--active" : "project-chat"
          }
          type="button"
          ref={focused ? activeRef : undefined}
          aria-label={`${recent ? "Open recent chat" : "Open chat"} ${displayTitle}${tab.pinned ? ", pinned" : ""}${approval ? `, ${approval}` : ""}`}
          aria-description={paired ? "Visible in split pane" : undefined}
          data-chat-id={tab.id}
          aria-current={focused ? "page" : undefined}
          onClick={() => {
            actions.hoverHide();
            clearAgentRailUnread(tab.id);
            if (selected && sessionRailFinished(status))
              markChatRead(tab.id, tab.finishedAt ?? 0);
            if (selected)
              useAgentChatSplitStore
                .getState()
                .replaceFocusedSlot(projectId, viewedId, tab.id);
            void openRailChat(projectId, tab.id);
          }}
        >
          <span className="project-chat__copy">
            <span className="project-chat__title">
              <span className="project-chat__title-label">{displayTitle}</span>
              {paired ? (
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
            state={trailing}
            updatedAt={tab.updatedAt}
          />
          <div className="project-chat__quick-actions">
            {canSplit ? (
              <button
                type="button"
                aria-label={`Open ${displayTitle} to the side`}
                data-tooltip="Open to the side"
                onClick={() => {
                  actions.hoverHide();
                  useAgentChatSplitStore
                    .getState()
                    .openChatToSide(projectId, viewedId, tab.id);
                }}
              >
                <Columns2 size={14} aria-hidden="true" />
              </button>
            ) : null}
            <button
              type="button"
              aria-label={`${pinAction} ${displayTitle}`}
              data-tooltip={`${pinAction} chat`}
              disabled={transitioning}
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
            open={menuOpen}
            disabled={transitioning}
            archiveDisabled={archiveDisabled}
            onOpenChange={(open) => actions.actionMenu(tab.id, open)}
            onRename={() => actions.startRename(tab.id)}
            onMarkUnread={
              sessionRailFinished(status)
                ? () => markRailChatUnread(tab.id)
                : undefined
            }
            onArchive={archive}
            triggerRef={(node) => actions.regTrigger(tab.id, node)}
          />
        </div>
      </div>
      {!recent && selected ? (
        <DelegatedPart
          part="SubthreadRailList"
          projectId={projectId}
          parentChatId={tab.id}
          activeTabId={activeId}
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
              focusAfterDismiss={() => actions.getTrigger(tab.id)}
            />
          )}
        />
      ) : null}
    </Fragment>
  );
});
