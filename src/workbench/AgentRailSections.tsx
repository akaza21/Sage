import { Folder, FolderOpen, Plus, SquarePen } from "../ui/leanIcons";
import { useState, type ReactNode } from "react";

import { useWorkbenchStore } from "../app/store";
import { useChatReadMarks } from "../features/chat/acp/chatReadMarks";
import { lazyParts } from "../features/chat/lazyParts";
import type { AgentRailChatItem, AgentRailProjectGroup } from "./agentChatRail";
import {
  MAX_AGENT_RAIL_PROJECT_PREVIEW_CHATS,
  visibleProjectChats,
} from "./agentChatRail";
import type * as ProjectMenuChunk from "./AgentProjectMenu";
import type * as AdvancedChunk from "./AgentRailAdvancedOptions";
import type * as ArchivedViewChunk from "./AgentArchivedChatsView";
import { AgentRailOptionsMenu } from "./AgentRailOptionsMenu";
import { AgentRailSection } from "./AgentRailSection";
import type { AgentPanelView } from "./agentPanelView";
import {
  matchesAgentRailFilter,
  orderAgentRailProjects,
} from "./agentRailStatusView";
import {
  agentRailSectionCollapsed,
  toggleAgentRailSection,
  type AgentRailViewPrefs,
} from "./agentRailViewPrefs";
import type * as RecentChatsChunk from "./AgentRecentChats";
import type * as CollapsedStatusChunk from "./CollapsedProjectStatus";
import type * as NavigationChunk from "./ProjectChatNavigation";

const NavigationPart = lazyParts<
  Omit<typeof NavigationChunk, "openChatWhenSettled">
>(() => import("./ProjectChatNavigation"));
const CollapsedStatusPart = lazyParts<typeof CollapsedStatusChunk>(
  () => import("./CollapsedProjectStatus"),
);
const RecentChatsPart = lazyParts<typeof RecentChatsChunk>(
  () => import("./AgentRecentChats"),
);
const ProjectMenuPart = lazyParts<typeof ProjectMenuChunk>(
  () => import("./AgentProjectMenu"),
);
const AdvancedPart = lazyParts<
  Pick<typeof AdvancedChunk, "AgentRailSpecialView" | "AgentRailAutoPinWatcher">
>(() => import("./AgentRailAdvancedOptions"));
const ArchivedViewPart = lazyParts<
  Pick<typeof ArchivedViewChunk, "AgentArchivedChatsView">
>(() => import("./AgentArchivedChatsView"));

const subNode = (text: string | null | undefined) =>
  text ? (
    <span className="project-chat__subtitle">
      <Folder size={11} aria-hidden="true" />
      <span>{text}</span>
    </span>
  ) : null;

function ProjectEntry({
  group,
  selected,
  currentChatId,
  prefs,
  currentBranch,
  onShowAll,
}: {
  group: AgentRailProjectGroup;
  selected: boolean;
  currentChatId: string | null;
  prefs: AgentRailViewPrefs;
  currentBranch?: string | null;
  onShowAll: (projectId: string) => void;
}) {
  const expanded = !agentRailSectionCollapsed(`project:${group.id}`);
  const [showAll, setShowAll] = useState(false);
  const chats = visibleProjectChats(
    group.chats,
    selected ? currentChatId : null,
    prefs.ordering,
    showAll,
  );
  const hidden =
    group.chats.length > MAX_AGENT_RAIL_PROJECT_PREVIEW_CHATS && !showAll;
  const totalCount = group.totalChatCount ?? group.chats.length;
  const more =
    hidden || group.truncated
      ? {
          label: `See all (${totalCount})`,
          onClick: () => (hidden ? setShowAll(true) : onShowAll(group.id)),
        }
      : showAll
        ? { label: "Show less", onClick: () => setShowAll(false) }
        : undefined;
  const FolderIcon = expanded && group.chats.length > 0 ? FolderOpen : Folder;
  const { openNewChatDraft, switchProject } = useWorkbenchStore.getState();
  const newChat = () => void openNewChatDraft(group.id);
  const accessible = group.accessibleLabel ?? group.name;
  return (
    <div className="project-entry">
      <div className="project-entry__header">
        <button
          className={`project-row ${selected ? "project-row--active" : ""}`}
          type="button"
          aria-current={selected ? "page" : undefined}
          title={accessible}
          aria-label={`Project ${accessible}`}
          aria-expanded={expanded}
          onClick={() => toggleAgentRailSection(`project:${group.id}`)}
        >
          <FolderIcon size={16} aria-hidden="true" />
          <span className="project-row__name">{group.name}</span>
          {group.subtitle ? (
            <span className="project-row__suffix">{group.subtitle}</span>
          ) : null}
        </button>
        <div className="project-entry__trailing">
          {!expanded ? (
            <CollapsedStatusPart
              part="CollapsedProjectStatus"
              chats={group.chats}
              selected={selected}
            />
          ) : null}
          <div className="project-entry__actions">
            <ProjectMenuPart
              part="AgentProjectMenu"
              projectId={group.id}
              name={group.name}
              onCreateChat={newChat}
              onOpenProject={() => void switchProject(group.id)}
            />
            <button
              className="project-entry__new-chat"
              type="button"
              aria-label={`New chat in ${group.name}`}
              data-tooltip=""
              onClick={newChat}
            >
              <SquarePen size={14} aria-hidden="true" />
            </button>
          </div>
        </div>
      </div>
      {expanded ? (
        <NavigationPart
          part="ProjectChatNavigation"
          projectId={group.id}
          chats={chats}
          archived={selected ? undefined : group.archived}
          more={more}
          selected={selected}
          projectChatCount={totalCount}
          subtitle={subNode(
            prefs.showSubtitle && selected ? currentBranch : null,
          )}
        />
      ) : null}
    </div>
  );
}

export function AgentRailSections({
  view = "home",
  pinned,
  projects,
  recent,
  unscoped = [],
  all,
  allOverflowProjectId,
  currentProjectId,
  currentChatId,
  prefs,
  onCreateProject,
  onShowMore,
}: {
  view?: AgentPanelView;
  pinned: ReadonlyArray<AgentRailChatItem>;
  projects: AgentRailProjectGroup[];
  recent: ReadonlyArray<AgentRailChatItem>;
  unscoped?: AgentRailProjectGroup[];
  all: ReadonlyArray<AgentRailChatItem>;
  allOverflowProjectId: string | null;
  currentProjectId: string | null;
  currentChatId: string | null;
  prefs: AgentRailViewPrefs;
  onCreateProject: () => void;
  onShowMore: (projectId: string) => void;
}) {
  const activeArchived = useWorkbenchStore((s) => s.archivedChats);
  const rawBranch = useWorkbenchStore(
    (s) => s.selectedRepositoryStatus?.branch,
  );
  const currentBranch =
    rawBranch && !rawBranch.endsWith(" (detached)") ? rawBranch : null;
  const readMarks = useChatReadMarks();
  const allFilter = prefs.chatFilter === "all";
  const match = (chat: AgentRailChatItem["chat"]) =>
    matchesAgentRailFilter(chat, prefs.chatFilter, readMarks);
  const sortedProjects = orderAgentRailProjects(
    allFilter
      ? projects
      : projects.map((g) => ({ ...g, chats: g.chats.filter(match) })),
    prefs.projectSort,
  );
  const filterItems = (items: ReadonlyArray<AgentRailChatItem>) =>
    allFilter ? items : items.filter((i) => match(i.chat));
  const visibleRecent = filterItems(recent);
  const visibleAll = filterItems(all);
  const archived = unscoped.filter(
    (g) => (g.id === currentProjectId ? activeArchived : g.archived).length > 0,
  );
  const actions = (
    <>
      <AgentRailOptionsMenu />
      <button
        type="button"
        aria-label="Create project"
        data-tooltip=""
        onClick={onCreateProject}
      >
        <Plus size={14} aria-hidden="true" />
      </button>
    </>
  );
  const listProps = {
    currentProjectId,
    currentBranch,
    showSubtitle: prefs.showSubtitle,
  };
  const pinnedSection =
    pinned.length > 0 ? (
      <AgentRailSection id="pinned" label="Pinned">
        <div className="agent-rail-flat-list">
          {pinned.map((item) => (
            <NavigationPart
              part="ProjectChatNavigation"
              key={`${item.projectId}:${item.chat.id}`}
              projectId={item.projectId}
              chats={[item.chat]}
              selected={item.projectId === currentProjectId}
              hideArchived
              flat
              projectChatCount={item.projectChatCount}
              allowArchiveLast={item.isInternal}
              subtitle={subNode(
                prefs.showSubtitle && !item.isInternal
                  ? item.projectId === currentProjectId && currentBranch
                    ? `${item.projectName} · ${currentBranch}`
                    : item.projectName
                  : null,
              )}
            />
          ))}
        </div>
      </AgentRailSection>
    ) : null;
  const onSearchMore =
    allOverflowProjectId === null
      ? undefined
      : () => onShowMore(allOverflowProjectId);
  const projectsSection = (
    <AgentRailSection id="projects" label="Projects" actions={actions}>
      {sortedProjects.map((group) => (
        <ProjectEntry
          key={group.id}
          group={group}
          selected={group.id === currentProjectId}
          currentChatId={currentChatId}
          prefs={prefs}
          currentBranch={currentBranch}
          onShowAll={onShowMore}
        />
      ))}
      {sortedProjects.length === 0 ? (
        <p className="project-empty-copy">
          Create a project to group chats and work with your files.
        </p>
      ) : null}
    </AgentRailSection>
  );
  const specialMode =
    view === "recent"
      ? "recent"
      : view === "home" && prefs.archivedOnly
        ? "archived"
        : view === "home" && prefs.organize === "status"
          ? "status"
          : null;
  let body: ReactNode;
  if (view === "archived") {
    body = <ArchivedViewPart part="AgentArchivedChatsView" />;
  } else if (specialMode) {
    body = (
      <>
        {specialMode === "status" ? pinnedSection : null}
        <AdvancedPart
          part="AgentRailSpecialView"
          mode={specialMode}
          Section={AgentRailSection}
          groups={specialMode === "archived" ? [...projects, ...unscoped] : []}
          items={specialMode === "recent" ? [...pinned, ...all] : visibleAll}
          archived={specialMode === "status" ? archived : []}
          onSearchMore={onSearchMore}
          actions={actions}
          {...listProps}
        />
      </>
    );
  } else if (view === "projects") {
    body = projectsSection;
  } else {
    const listMode = prefs.organize === "list";
    body = (
      <>
        {pinnedSection}
        {listMode ? null : projectsSection}
        {listMode || visibleRecent.length > 0 || archived.length > 0 ? (
          <AgentRailSection
            id="recent"
            label="Chats"
            collapsible={false}
            actions={
              listMode ? (
                actions
              ) : (
                <button
                  type="button"
                  aria-label="New chat"
                  data-tooltip=""
                  onClick={() =>
                    void useWorkbenchStore.getState().openNewChatDraft()
                  }
                >
                  <Plus size={14} aria-hidden="true" />
                </button>
              )
            }
          >
            <RecentChatsPart
              part="AgentRecentChats"
              items={listMode ? visibleAll : visibleRecent}
              groups={archived}
              recent={!listMode}
              onSearchMore={listMode ? onSearchMore : undefined}
              {...listProps}
            />
          </AgentRailSection>
        ) : null}
      </>
    );
  }
  return (
    <>
      {prefs.autoPin ? <AdvancedPart part="AgentRailAutoPinWatcher" /> : null}
      {body}
    </>
  );
}
