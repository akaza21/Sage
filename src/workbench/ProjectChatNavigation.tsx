import { Archive, Columns2 } from "../ui/leanIcons";
import { Pin, PinOff } from "../ui/leanIconNodesLazy";

import { Fragment, useEffect, useRef, useState, type ReactNode } from "react";
import type { AgentRailChat, ArchivedChatSummary } from "../domain/workbench";

import { useWorkbenchStore } from "../app/store";
import { usePinnedAgentChatOwner } from "../app/agentChatOwner";
import { chatDisplayTitle } from "../domain/chatTitle";
import {
  useChatsAwaitingApproval,
  useChatsAwaitingInput,
} from "../features/chat/acp/awaitingApproval";
import {
  markChatRead,
  useChatReadMarks,
} from "../features/chat/acp/chatReadMarks";
import {
  sessionRailFinished,
  sessionRailPill,
  sessionRailUnreadVisible,
} from "../features/chat/acp/sessionRail";
import { lazyParts } from "../features/chat/lazyParts";
import {
  clearAgentRailUnread,
  useAgentRailInteractions,
} from "./agentRailInteractions";
import {
  archiveRailChatWithUndo,
  markRailChatUnread,
  pinRailChat,
  useRailHoverCard,
} from "./railChatActions";
import { agentRailTrailingState } from "./agentRailStatusView";
import { ProjectChatActionMenu } from "./ProjectChatActionMenu";
import { ProjectChatTrailingState } from "./ProjectChatTrailingState";
import { ProjectChatHoverCard } from "./ProjectChatHoverCard";
import { agentRailHoverAge } from "./agentRailHoverAge";
import type * as RenameChunk from "./ProjectChatRename";
import { chatRowErrorId } from "./chatRowError";
import { openRailChat, useHeldRailChatScope } from "./heldRailChatOpen";
import { LazyModuleBoundary } from "../ui/LazyModuleBoundary";
import type * as DelegatedChunk from "./DelegatedSubthreads";
import {
  isDelegatedSubthreadId,
  isSideChatId,
  useParentChatStatus,
  useRailChatId,
} from "./sideChatState";
import {
  isChatInSplitPair,
  useAgentChatSplitStore,
} from "./agentChatSplitStore";
const DelegatedPart = lazyParts<
  Pick<typeof DelegatedChunk, "SubthreadRailList">
>(() => import("./DelegatedSubthreads"));
const RenamePart = lazyParts<typeof RenameChunk>(
  () => import("./ProjectChatRename"),
);

const loadArchivedChatList = () => import("./ArchivedChatList");
const loadChatRowErrorNotice = () => import("./ChatRowErrorNotice");

// Notification clicks load the held-open slot through this lazy rail entry.
// eslint-disable-next-line react-refresh/only-export-components
export { openChatWhenSettled } from "./heldRailChatOpen";

const EMPTY_ARCHIVED: ArchivedChatSummary[] = [];

export function ProjectChatNavigation({
  projectId,
  chats,
  archived,
  more,
  selected,
  hideArchived = false,
  flat = false,
  projectChatCount,
  allowArchiveLast = false,
  recent = false,
  suppressActive = false,
  subtitle,
}: {
  projectId: string;
  chats: AgentRailChat[];
  archived?: ArchivedChatSummary[];
  more?: { label: string; onClick: () => void };
  selected: boolean;
  hideArchived?: boolean;
  flat?: boolean;
  projectChatCount?: number;
  allowArchiveLast?: boolean;
  recent?: boolean;
  suppressActive?: boolean;
  subtitle?: ReactNode;
}) {
  const [renamingChatId, setRenamingChatId] = useState<string | null>(null);
  const renameTriggerRefs = useRef(new Map<string, HTMLButtonElement>());
  const pendingFocusId = useRef<string | null>(null);
  const [actionMenuChatId, setActionMenuChatId] = useState<string | null>(null);
  const activeRowRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!renamingChatId && pendingFocusId.current) {
      renameTriggerRefs.current.get(pendingFocusId.current)?.focus();
      pendingFocusId.current = null;
    }
  }, [renamingChatId]);
  const closeRename = (chatId: string) => {
    pendingFocusId.current = chatId;
    setRenamingChatId(null);
  };
  useHeldRailChatScope();
  const interactions = useAgentRailInteractions();
  const archivedChats = useWorkbenchStore((s) =>
    selected ? s.archivedChats : (archived ?? EMPTY_ARCHIVED),
  );
  // Recents repeats chats the project tree lists, so a refused row action
  // reports once, on the project tree's row.
  const rowError = useWorkbenchStore((s) =>
    !recent && s.chatRowError?.projectId === projectId ? s.chatRowError : null,
  );
  const activeTabId = useRailChatId(useWorkbenchStore((s) => s.activeTabId));
  const viewedChatId = useRailChatId(usePinnedAgentChatOwner() ?? activeTabId);
  const persistentPair = useAgentChatSplitStore((s) => s.persistentPair);
  const projectName = useWorkbenchStore(
    (s) =>
      s.projects.find((p) => p.id === projectId)?.name ??
      (s.project?.id === projectId ? s.project.name : undefined),
  );
  const hoverCard = useRailHoverCard();
  const projectTransitioning = useWorkbenchStore((s) => s.projectTransitioning);
  const parentChatStatus = useParentChatStatus();
  const chatTabs = chats.filter(
    (c) => !isSideChatId(c.id) && !isDelegatedSubthreadId(c.id),
  );
  const hoverChat = chatTabs.find((t) => t.id === hoverCard.card?.chatId);
  const awaitingApprovalIds = useChatsAwaitingApproval();
  const awaitingInputIds = useChatsAwaitingInput();
  const readMarks = useChatReadMarks();
  useEffect(() => {
    if (!projectTransitioning)
      activeRowRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [activeTabId, projectTransitioning, selected, suppressActive]);

  return (
    <div className="project-chats">
      {hoverChat && hoverCard.card ? (
        <ProjectChatHoverCard
          row={hoverCard.card.row}
          age={agentRailHoverAge(hoverChat.updatedAt, hoverCard.card.shownAt)}
          title={chatDisplayTitle(hoverChat.title)}
          project={projectName}
        />
      ) : null}
      {chatTabs.map((tab) => {
        const displayTitle = chatDisplayTitle(tab.title);
        if (renamingChatId === tab.id) {
          return (
            <RenamePart
              part="ProjectChatRename"
              key={tab.id}
              chatId={tab.id}
              projectId={projectId}
              title={displayTitle}
              onDone={closeRename}
            />
          );
        }
        const viewed = selected && tab.id === viewedChatId;
        const focused = !suppressActive && selected && tab.id === activeTabId;
        const inSplitPair =
          selected && isChatInSplitPair(persistentPair, projectId, tab.id);
        const pairedUnfocused = inSplitPair && !focused;
        const canSplitRow =
          selected &&
          !projectTransitioning &&
          Boolean(viewedChatId) &&
          tab.id !== viewedChatId &&
          !inSplitPair;
        const status = parentChatStatus(tab.id, tab.status);
        const unread =
          interactions.unread.has(tab.id) ||
          sessionRailUnreadVisible({
            focused: viewed,
            status: tab.status,
            finishedAt: tab.finishedAt,
            readThrough: readMarks.get(tab.id),
          });
        const attention = interactions.attention.get(tab.id);
        const trailingState = agentRailTrailingState({
          status,
          unread,
          attention,
        });
        const PinIcon = tab.pinned ? PinOff : Pin;
        const pinAction = tab.pinned ? "Unpin" : "Pin";
        const archiveDisabled =
          projectTransitioning ||
          (!allowArchiveLast && (projectChatCount ?? chatTabs.length) <= 1);
        const archiveError =
          rowError?.chatId === tab.id && rowError.action === "archive"
            ? rowError
            : null;
        const archive = () =>
          archiveRailChatWithUndo(projectId, tab.id, displayTitle);
        const needsInput =
          attention === "input" || awaitingInputIds.has(tab.id);
        const approvalLabel = needsInput
          ? "Needs input"
          : sessionRailPill(awaitingApprovalIds.has(tab.id), attention);
        const inlinePill = needsInput ? "" : approvalLabel;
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
          <Fragment key={tab.id}>
            <div
              className={rowClass}
              onPointerEnter={(event) =>
                hoverCard.show(tab.id, event.currentTarget)
              }
              onPointerLeave={hoverCard.hide}
              onPointerDown={hoverCard.hide}
              onContextMenu={(event) => {
                if (projectTransitioning) return;
                event.preventDefault();
                setActionMenuChatId(tab.id);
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
                    <span className="project-chat__title-label">
                      {displayTitle}
                    </span>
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
                        useAgentChatSplitStore
                          .getState()
                          .openChatToSide(projectId, viewedChatId, tab.id);
                        void openRailChat(projectId, tab.id);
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
                      archiveError
                        ? chatRowErrorId(projectId, tab.id)
                        : undefined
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
                  open={actionMenuChatId === tab.id}
                  disabled={projectTransitioning}
                  archiveDisabled={archiveDisabled}
                  onOpenChange={(open) =>
                    setActionMenuChatId(open ? tab.id : null)
                  }
                  onRename={() => setRenamingChatId(tab.id)}
                  onMarkUnread={
                    sessionRailFinished(status)
                      ? () => markRailChatUnread(tab.id)
                      : undefined
                  }
                  onArchive={archive}
                  triggerRef={(node) => {
                    if (node) renameTriggerRefs.current.set(tab.id, node);
                    else renameTriggerRefs.current.delete(tab.id);
                  }}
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
                    focusAfterDismiss={() =>
                      renameTriggerRefs.current.get(tab.id) ?? null
                    }
                  />
                )}
              />
            ) : null}
          </Fragment>
        );
      })}

      {more ? (
        <button
          className="project-chat-more"
          type="button"
          onClick={more.onClick}
        >
          {more.label}
        </button>
      ) : null}

      {!hideArchived && archivedChats.length > 0 ? (
        <LazyModuleBoundary
          load={loadArchivedChatList}
          label="Archived chats"
          fallback={null}
          render={(List) => (
            <List projectId={projectId} chats={archivedChats} />
          )}
        />
      ) : null}
    </div>
  );
}
