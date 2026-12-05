import { Folder } from "../ui/leanIcons";
import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { AgentRailChat, ArchivedChatSummary } from "../domain/workbench";

import { useWorkbenchStore } from "../app/store";
import { usePinnedAgentChatOwner } from "../app/agentChatOwner";
import { chatDisplayTitle } from "../domain/chatTitle";
import {
  useChatsAwaitingApproval,
  useChatsAwaitingInput,
} from "../features/chat/acp/awaitingApproval";
import { useChatReadMarks } from "../features/chat/acp/chatReadMarks";
import {
  sessionRailPill,
  sessionRailUnreadVisible,
} from "../features/chat/acp/sessionRail";
import { LazyModuleBoundary } from "../ui/LazyModuleBoundary";
import type { AgentRailChatItem } from "./agentChatRail";
import { useAgentRailInteractions } from "./agentRailInteractions";
import { useRailHoverCard } from "./railChatActions";
import { agentRailTrailingState } from "./agentRailStatusView";
import { ProjectChatHoverCard } from "./ProjectChatHoverCard";
import { agentRailHoverAge } from "./agentRailHoverAge";
import { openChatWhenSettled, useHeldRailChatScope } from "./heldRailChatOpen";
import { ProjectChatRow } from "./ProjectChatRow";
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

const loadArchivedChatList = () => import("./ArchivedChatList");

// Notification clicks load the held-open slot through this lazy rail entry.
// eslint-disable-next-line react-refresh/only-export-components
export { openChatWhenSettled };

const EMPTY_ARCHIVED: ArchivedChatSummary[] = [];

const subtitleNode = (text: string | null | undefined) =>
  text ? (
    <span className="project-chat__subtitle">
      <Folder size={11} aria-hidden="true" />
      <span>{text}</span>
    </span>
  ) : null;

interface NormalizedRow {
  key: string;
  tab: AgentRailChat;
  projectId: string;
  projectName?: string;
  selected: boolean;
  projectChatCount?: number;
  allowArchiveLast: boolean;
  recent: boolean;
  suppressActive: boolean;
  subtitle?: ReactNode;
}

export const ProjectChatNavigation = memo(function ProjectChatNavigation({
  projectId = "",
  chats = [],
  items,
  currentProjectId,
  currentBranch,
  showSubtitle = false,
  archived,
  more,
  selected = false,
  hideArchived = false,
  flat = false,
  projectChatCount,
  allowArchiveLast = false,
  recent = false,
  suppressActive = false,
  subtitle,
}: {
  projectId?: string;
  chats?: AgentRailChat[];
  items?: ReadonlyArray<AgentRailChatItem>;
  currentProjectId?: string | null;
  currentBranch?: string | null;
  showSubtitle?: boolean;
  archived?: ArchivedChatSummary[];
  more?: { label: string; onClick: () => void };
  selected?: boolean;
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
  const closeRename = useCallback((chatId: string) => {
    pendingFocusId.current = chatId;
    setRenamingChatId(null);
  }, []);
  const handleActionMenuChange = useCallback(
    (chatId: string, open: boolean) =>
      setActionMenuChatId(open ? chatId : null),
    [],
  );
  const handleStartRename = useCallback(
    (chatId: string) => setRenamingChatId(chatId),
    [],
  );
  const registerRenameTrigger = useCallback(
    (chatId: string, node: HTMLButtonElement | null) => {
      if (node) renameTriggerRefs.current.set(chatId, node);
      else renameTriggerRefs.current.delete(chatId);
    },
    [],
  );
  const getRenameTrigger = useCallback(
    (chatId: string) => renameTriggerRefs.current.get(chatId) ?? null,
    [],
  );
  useHeldRailChatScope();
  const interactions = useAgentRailInteractions();
  const archivedChats = useWorkbenchStore((s) =>
    items
      ? EMPTY_ARCHIVED
      : selected
        ? s.archivedChats
        : (archived ?? EMPTY_ARCHIVED),
  );
  // Recents repeats chats the project tree lists, so a refused row action
  // reports once, on the project tree's row.
  const rowError = useWorkbenchStore((s) =>
    items
      ? s.chatRowError
      : !recent && s.chatRowError?.projectId === projectId
        ? s.chatRowError
        : null,
  );
  const activeTabId = useRailChatId(useWorkbenchStore((s) => s.activeTabId));
  const viewedChatId = useRailChatId(usePinnedAgentChatOwner() ?? activeTabId);
  const persistentPair = useAgentChatSplitStore((s) => s.persistentPair);
  const singleProjectName = useWorkbenchStore((s) =>
    items
      ? undefined
      : (s.projects.find((p) => p.id === projectId)?.name ??
        (s.project?.id === projectId ? s.project.name : undefined)),
  );
  const hoverCard = useRailHoverCard();
  const projectTransitioning = useWorkbenchStore((s) => s.projectTransitioning);
  const parentChatStatus = useParentChatStatus();
  const rows = useMemo<NormalizedRow[]>(() => {
    if (items) {
      return items
        .filter(
          (item) =>
            !isSideChatId(item.chat.id) &&
            !isDelegatedSubthreadId(item.chat.id),
        )
        .map((item) => {
          const itemSelected = item.projectId === currentProjectId;
          const label =
            showSubtitle && !item.isInternal
              ? itemSelected && currentBranch
                ? `${item.projectName} · ${currentBranch}`
                : item.projectName
              : null;
          const itemRecent = recent && !item.isInternal;
          return {
            key: `${item.projectId}:${item.chat.id}`,
            tab: item.chat,
            projectId: item.projectId,
            projectName: item.isInternal ? undefined : item.projectName,
            selected: itemSelected,
            projectChatCount: item.projectChatCount,
            allowArchiveLast: Boolean(item.isInternal),
            recent: itemRecent,
            suppressActive: suppressActive || itemRecent,
            subtitle: subtitleNode(label),
          };
        });
    }
    return chats
      .filter((c) => !isSideChatId(c.id) && !isDelegatedSubthreadId(c.id))
      .map((tab) => ({
        key: tab.id,
        tab,
        projectId,
        projectName: singleProjectName,
        selected,
        projectChatCount,
        allowArchiveLast,
        recent,
        suppressActive,
        subtitle,
      }));
  }, [
    allowArchiveLast,
    chats,
    currentBranch,
    currentProjectId,
    items,
    projectChatCount,
    projectId,
    recent,
    selected,
    showSubtitle,
    singleProjectName,
    subtitle,
    suppressActive,
  ]);
  const hoverRow = hoverCard.card
    ? rows.find((r) => r.tab.id === hoverCard.card?.chatId)
    : undefined;
  const awaitingApprovalIds = useChatsAwaitingApproval();
  const awaitingInputIds = useChatsAwaitingInput();
  const readMarks = useChatReadMarks();
  useEffect(() => {
    if (!projectTransitioning)
      activeRowRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [activeTabId, projectTransitioning, selected, suppressActive]);

  return (
    <div className="project-chats">
      {hoverRow && hoverCard.card ? (
        <ProjectChatHoverCard
          row={hoverCard.card.row}
          age={agentRailHoverAge(
            hoverRow.tab.updatedAt,
            hoverCard.card.shownAt,
          )}
          title={chatDisplayTitle(hoverRow.tab.title)}
          project={hoverRow.projectName}
        />
      ) : null}
      {rows.map((row) => {
        const { tab } = row;
        const viewed = row.selected && tab.id === viewedChatId;
        const focused =
          !row.suppressActive && row.selected && tab.id === activeTabId;
        const inSplitPair =
          row.selected &&
          isChatInSplitPair(persistentPair, row.projectId, tab.id);
        const pairedUnfocused = inSplitPair && !focused;
        const canSplitRow =
          row.selected &&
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
        const archiveDisabled =
          projectTransitioning ||
          (!row.allowArchiveLast && (row.projectChatCount ?? rows.length) <= 1);
        const archiveError =
          !row.recent &&
          rowError?.projectId === row.projectId &&
          rowError.chatId === tab.id &&
          rowError.action === "archive"
            ? rowError
            : null;
        const needsInput =
          attention === "input" || awaitingInputIds.has(tab.id);
        const approvalLabel = needsInput
          ? "Needs input"
          : sessionRailPill(awaitingApprovalIds.has(tab.id), attention);
        const inlinePill = needsInput ? "" : approvalLabel;
        return (
          <ProjectChatRow
            key={row.key}
            tab={tab}
            projectId={row.projectId}
            selected={row.selected}
            flat={flat}
            recent={row.recent}
            renaming={renamingChatId === tab.id}
            focused={focused}
            pairedUnfocused={pairedUnfocused}
            canSplitRow={canSplitRow}
            viewedChatId={viewedChatId}
            activeTabId={activeTabId}
            status={status}
            trailingState={trailingState}
            inlinePill={inlinePill}
            approvalLabel={approvalLabel}
            needsInput={needsInput}
            projectTransitioning={projectTransitioning}
            archiveDisabled={archiveDisabled}
            archiveError={archiveError}
            actionMenuOpen={actionMenuChatId === tab.id}
            subtitle={row.subtitle}
            activeRowRef={activeRowRef}
            onHoverShow={hoverCard.show}
            onHoverHide={hoverCard.hide}
            onActionMenuChange={handleActionMenuChange}
            onStartRename={handleStartRename}
            onCloseRename={closeRename}
            onRegisterRenameTrigger={registerRenameTrigger}
            getRenameTrigger={getRenameTrigger}
          />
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
});
