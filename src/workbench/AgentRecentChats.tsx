import { memo } from "react";
import type { AgentRailChatItem, AgentRailProjectGroup } from "./agentChatRail";
import { lazyParts } from "../features/chat/lazyParts";
import type * as NavigationChunk from "./ProjectChatNavigation";
const NavigationPart = lazyParts<
  Omit<typeof NavigationChunk, "openChatWhenSettled">
>(() => import("./ProjectChatNavigation"));

export const AgentRecentChats = memo(function AgentRecentChats({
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
      {items.length > 0 ? (
        <div className="agent-rail-flat-list">
          <NavigationPart
            part="ProjectChatNavigation"
            items={items}
            currentProjectId={currentProjectId}
            currentBranch={currentBranch}
            showSubtitle={showSubtitle}
            recent={recent}
            hideArchived
            flat
          />
        </div>
      ) : null}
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
});
