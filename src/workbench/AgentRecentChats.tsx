import type { AgentRailChatItem, AgentRailProjectGroup } from "./agentChatRail";
import { lazyParts } from "../features/chat/lazyParts";
import { Folder } from "../ui/leanIcons";
import type * as NavigationChunk from "./ProjectChatNavigation";
const NavigationPart = lazyParts<
  Omit<typeof NavigationChunk, "openChatWhenSettled">
>(() => import("./ProjectChatNavigation"));

export function AgentRecentChats({
  items,
  groups = [],
  currentProjectId,
  currentBranch,
  recent = false,
  showSubtitle = false,
  onSearchMore,
}: {
  items: readonly AgentRailChatItem[];
  groups?: AgentRailProjectGroup[];
  currentProjectId: string | null;
  currentBranch?: string | null;
  recent?: boolean;
  showSubtitle?: boolean;
  onSearchMore?: () => void;
}) {
  return (
    <>
      <div className="agent-rail-flat-list">
        {items.map((item) => {
          const label =
            showSubtitle && !item.isInternal
              ? item.projectId === currentProjectId && currentBranch
                ? `${item.projectName} · ${currentBranch}`
                : item.projectName
              : null;
          return (
            <NavigationPart
              part="ProjectChatNavigation"
              key={`${item.projectId}:${item.chat.id}`}
              projectId={item.projectId}
              chats={[item.chat]}
              selected={item.projectId === currentProjectId}
              hideArchived
              flat
              projectChatCount={item.projectChatCount}
              recent={recent && !item.isInternal}
              suppressActive={recent && !item.isInternal}
              allowArchiveLast={item.isInternal}
              subtitle={
                label ? (
                  <span className="project-chat__subtitle">
                    <Folder size={11} aria-hidden="true" />
                    <span>{label}</span>
                  </span>
                ) : null
              }
            />
          );
        })}
      </div>
      {onSearchMore ? (
        <button
          className="project-chat-more"
          type="button"
          onClick={onSearchMore}
        >
          Show more
        </button>
      ) : null}
      {groups.map((group) => (
        <NavigationPart
          part="ProjectChatNavigation"
          key={group.id}
          projectId={group.id}
          chats={[]}
          archived={group.archived}
          selected={group.id === currentProjectId}
          flat
        />
      ))}
    </>
  );
}
