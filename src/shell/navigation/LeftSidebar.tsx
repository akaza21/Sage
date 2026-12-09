import {
  dispatchLoadRepositoryInventory,
  dispatchOpenNewChatDraft,
  readWorkbenchTabs,
  useActiveTabId,
  useOpenProject,
  useProjectList,
  useProjectTransitioning,
  useUnscopedChats,
  useWorkbenchTabs,
} from "../../app/workbenchReads";
import { Plus, Search } from "../../ui/leanIcons";

import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";

import {
  ChatSearchPart,
  lazyParts,
  loadCreateProjectDialog,
} from "../../features/chat";
import {
  CHAT_SEARCH_ALL_FOLDERS_ID,
  hasChatSearchFolderRequest,
  requestChatSearchInFolder,
  subscribeChatSearchFolderRequest,
} from "../../features/chatSearch";
import { usesMetaModifier } from "../../ui/shortcutLabel";
import { useEnterMotion } from "../../ui/resizeSession";
import {
  deriveAgentRailSections,
  groupAgentRailProjects,
} from "./agentChatRail";
import { AgentIconRail } from "./AgentIconRail";
import { useAgentPanelView } from "../artifacts/agentPanelView";
import type * as ArchiveNoticeChunk from "./AgentRailArchiveNotice";
import {
  pruneAgentRailInteractions,
  useAgentRailInteractions,
} from "./agentRailInteractions";
import { AgentRailSections } from "./AgentRailSections";
import {
  expandAgentRailSection,
  useAgentRailViewPrefs,
  useRailChatId,
} from "./agentRailViewPrefs";
const ArchiveNoticePart = lazyParts<typeof ArchiveNoticeChunk>(
  () => import("./AgentRailArchiveNotice"),
);
const CreateProjectPart = lazyParts(loadCreateProjectDialog);

export function ChatSearchGate({
  triggerRef,
}: {
  triggerRef: RefObject<HTMLButtonElement | null>;
}) {
  const [armed, setArmed] = useState(hasChatSearchFolderRequest);
  useEffect(() => {
    if (armed) return;
    const arm = () => setArmed(true);
    if (hasChatSearchFolderRequest()) arm();
    return subscribeChatSearchFolderRequest(arm);
  }, [armed]);
  return armed ? (
    <ChatSearchPart
      part="ChatSearchControl"
      showTrigger={false}
      triggerRef={triggerRef}
    />
  ) : null;
}

export const LeftSidebar = memo(function LeftSidebar({
  inert = false,
  railRef,
}: {
  inert?: boolean;
  railRef?: (node: HTMLElement | null) => void;
} = {}) {
  const projects = useProjectList();
  const unscopedChats = useUnscopedChats();
  const project = useOpenProject();
  const tabs = useWorkbenchTabs();
  const projectTransitioning = useProjectTransitioning();
  const activeTabId = useActiveTabId();
  const railChatId = useRailChatId(activeTabId);
  const previousChatId = useRef(railChatId);
  const [creatingProject, setCreatingProject] = useState(false);
  const searchTriggerRef = useRef<HTMLButtonElement>(null);
  const interactions = useAgentRailInteractions();
  const view = useAgentPanelView((s) => s.view);
  const groups = useMemo(() => {
    const chats = tabs.filter((tab) => tab.kind === "chat");
    const internal = Boolean(project?.isInternal);
    const group = (list: typeof projects, isInternal = false) =>
      groupAgentRailProjects({
        projects: list,
        isInternal,
        currentProjectId:
          isInternal === internal ? (project?.id ?? null) : null,
        currentChats: isInternal === internal ? chats : [],
      });
    return [...group(projects), ...group(unscopedChats, true)];
  }, [project, projects, unscopedChats, tabs]);
  const prefs = useAgentRailViewPrefs();
  useEffect(() => {
    if (projectTransitioning) return;
    if (previousChatId.current !== railChatId) {
      previousChatId.current = railChatId;
      const active = readWorkbenchTabs().find((tab) => tab.id === railChatId);
      expandAgentRailSection("projects");
      expandAgentRailSection(
        active?.pinned ? "pinned" : `project:${project?.id}`,
      );
    }
  }, [railChatId, project?.id, projectTransitioning]);
  useEffect(() => {
    pruneAgentRailInteractions(
      new Set(groups.flatMap((group) => group.chats.map((chat) => chat.id))),
    );
  }, [groups]);
  const sections = useMemo(
    () =>
      deriveAgentRailSections(groups, undefined, prefs.ordering, railChatId),
    [groups, prefs.ordering, railChatId],
  );

  const rootScopeKey = project
    ? `${project.id}\0${project.roots.map((r) => `${r.id}:${r.availability}`).join(",")}`
    : "";
  useEffect(() => {
    if (!rootScopeKey || projectTransitioning) return;
    void dispatchLoadRepositoryInventory();
  }, [rootScopeKey, projectTransitioning]);

  const openCreateProject = useCallback(() => setCreatingProject(true), []);

  const asideRef = useRef<HTMLElement | null>(null);
  useEnterMotion(asideRef, !inert);
  return (
    <aside
      className="project-sidebar"
      ref={(node) => {
        asideRef.current = node;
        railRef?.(node);
      }}
      aria-label="Projects and chats"
      data-hide-timestamps={prefs.showTimestamps ? undefined : ""}
      data-hide-badges={prefs.showStatusBadges ? undefined : ""}
      inert={inert}
      aria-hidden={inert || undefined}
    >
      <ChatSearchGate triggerRef={searchTriggerRef} />
      {creatingProject ? (
        <CreateProjectPart
          part="CreateProjectDialog"
          onClose={() => setCreatingProject(false)}
        />
      ) : null}
      <AgentIconRail inert={inert} />
      <div className="project-sidebar__actions">
        <button
          className="project-action project-action--primary"
          type="button"
          data-tooltip=""
          aria-label="New chat"
          aria-keyshortcuts={usesMetaModifier() ? "Meta+N" : "Control+N"}
          disabled={projectTransitioning}
          onClick={() =>
            void dispatchOpenNewChatDraft(
              project?.roots.length && !project.isInternal ? project.id : null,
            )
          }
        >
          <span className="project-action__box" aria-hidden="true">
            <Plus size={14} />
          </span>
          <span>New chat</span>
        </button>
        <button
          ref={searchTriggerRef}
          aria-label="Search chats"
          className="project-action"
          type="button"
          disabled={!project || projectTransitioning}
          onClick={() => {
            if (project) requestChatSearchInFolder(CHAT_SEARCH_ALL_FOLDERS_ID);
          }}
        >
          <Search size={16} aria-hidden="true" />
          <span>Search</span>
        </button>
      </div>
      <div className="project-sidebar__scroll">
        <AgentRailSections
          {...sections}
          view={view}
          currentProjectId={project?.id ?? null}
          currentChatId={railChatId}
          prefs={prefs}
          onCreateProject={openCreateProject}
          onShowMore={requestChatSearchInFolder}
        />
      </div>
      {interactions.undo ? (
        <ArchiveNoticePart part="AgentRailArchiveNotice" />
      ) : null}
    </aside>
  );
});
