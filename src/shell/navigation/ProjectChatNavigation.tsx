import {
  useActiveTabId,
  useArchivedChats,
  useOpenProject,
  useProjectList,
  useProjectTransitioning,
} from "../../app/workbenchReads";
import { Folder } from "../../ui/leanIcons";
import {
  memo,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { ArchivedChatSummary } from "../../domain/chat";
import type { AgentRailChat } from "../../domain/project";

import { useProjectChatRowError } from "../state/railLazySelectors";
import { usePinnedAgentChatOwner } from "../../shared/state/agentChatOwner";
import { chatDisplayTitle } from "../../domain/chatTitle";
import {
  useChatsAwaitingApproval,
  useChatsAwaitingInput,
} from "../../features/chat";
import { useChatReadMarks } from "../../features/chat";
import { sessionRailPill, sessionRailUnreadVisible } from "../../features/chat";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import type { AgentRailChatItem } from "./agentChatRail";
import { useAgentRailInteractions } from "./agentRailInteractions";
import { useRailHoverCard } from "./railChatActions";
import { agentRailTrailingState } from "./agentRailStatusView";
import { ProjectChatHoverCard } from "./ProjectChatHoverCard";
import { agentRailHoverAge } from "./ProjectChatTrailingState";
import { openChatWhenSettled, useHeldRailChatScope } from "./heldRailChatOpen";
import { ProjectChatRow } from "./ProjectChatRow";
import {
  isDelegatedSubthreadId,
  isSideChatId,
  useParentChatStatus,
} from "../../shared/state/sideChatState";
import { useRailChatId } from "./agentRailViewPrefs";
import {
  isChatInSplitPair,
  useAgentChatSplitStore,
} from "../agent/agentChatSplitStore";

const loadArchivedChatList = () => import("./ArchivedChatList");

// Notification clicks load the held-open slot through this lazy rail entry.
// eslint-disable-next-line react-refresh/only-export-components -- re-exported so notification clicks share this lazy rail chunk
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
  const hoverCard = useRailHoverCard();
  const rowActions = useMemo(
    () => ({
      hoverShow: hoverCard.show,
      hoverHide: hoverCard.hide,
      actionMenu: (chatId: string, open: boolean) =>
        setActionMenuChatId(open ? chatId : null),
      startRename: (chatId: string) => setRenamingChatId(chatId),
      closeRename: (chatId: string) => {
        pendingFocusId.current = chatId;
        setRenamingChatId(null);
      },
      regTrigger: (chatId: string, node: HTMLButtonElement | null) => {
        if (node) renameTriggerRefs.current.set(chatId, node);
        else renameTriggerRefs.current.delete(chatId);
      },
      getTrigger: (chatId: string) =>
        renameTriggerRefs.current.get(chatId) ?? null,
    }),
    [hoverCard.hide, hoverCard.show],
  );
  useHeldRailChatScope();
  const interactions = useAgentRailInteractions();
  const liveArchived = useArchivedChats();
  const archivedChats =
    !items && selected
      ? liveArchived
      : items
        ? EMPTY_ARCHIVED
        : (archived ?? EMPTY_ARCHIVED);
  // Recents repeats chats the project tree lists, so a refused row action
  // reports once, on the project tree's row.
  const rowError = useProjectChatRowError(projectId, Boolean(items), recent);
  const activeTabId = useRailChatId(useActiveTabId());
  const viewedChatId = useRailChatId(usePinnedAgentChatOwner() ?? activeTabId);
  const persistentPair = useAgentChatSplitStore((s) => s.persistentPair);
  const projects = useProjectList();
  const openProject = useOpenProject();
  const singleProjectName = items
    ? undefined
    : (projects.find((p) => p.id === projectId)?.name ??
      (openProject?.id === projectId ? openProject.name : undefined));
  const projectTransitioning = useProjectTransitioning();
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
        const approval = needsInput
          ? "Needs input"
          : sessionRailPill(awaitingApprovalIds.has(tab.id), attention);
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
            paired={pairedUnfocused}
            canSplit={canSplitRow}
            viewedId={viewedChatId}
            activeId={activeTabId}
            status={status}
            trailing={trailingState}
            approval={approval}
            needsInput={needsInput}
            transitioning={projectTransitioning}
            archiveDisabled={archiveDisabled}
            archiveError={archiveError}
            menuOpen={actionMenuChatId === tab.id}
            subtitle={row.subtitle}
            activeRef={activeRowRef}
            actions={rowActions}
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
