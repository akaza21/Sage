import { useState } from "react";
import { ChevronRight, FileDiff, Files } from "../../ui/leanIcons";
import type { AcpChatPage, ProjectGeneration } from "../../domain/acp";
import type { McpServer } from "../../domain/acp/acpMcp";
import { acpMcpDesktop } from "../../services/acpMcpDesktop";
import { useProjectGeneration } from "../../app/workbenchReads";
import type { AgentTool } from "./AgentToolsProvider";
import type { TaskChange } from "./taskResourceProjection";
import "./overview-extensions.css";
export { OverviewBackgroundTasks } from "./OverviewBackgroundTasks";
export { OverviewCustomizeMenu, OverviewHeader } from "./OverviewCustomizeMenu";
export { OverviewGoalsSection } from "./OverviewGoalsSection";
export { OverviewPullRequestsSection } from "./OverviewPullRequestsSection";

function sumDelta(changes: readonly TaskChange[]) {
  let added = 0;
  let removed = 0;
  for (const c of changes) {
    if (typeof c.additions === "number") added += c.additions;
    if (typeof c.deletions === "number") removed += c.deletions;
  }
  return { added, removed };
}

export function OverviewQuickNav({
  chatId,
  page,
  changes,
  changesCount,
  launch,
  finish,
}: {
  chatId: string;
  page: AcpChatPage | null;
  changes: readonly TaskChange[];
  changesCount: number;
  launch: (tool: AgentTool | "sessionImport", chatId?: string) => void;
  finish: (run: () => void) => void;
}) {
  const [pluginsOpen, setPluginsOpen] = useState(false);
  const [servers, setServers] = useState<readonly McpServer[] | null>(null);
  const projectGeneration = useProjectGeneration();
  const { added, removed } = sumDelta(changes);
  const currentSession = page?.sessions.find(
    (s) => s.id === page.currentSessionId,
  );

  const togglePlugins = () => {
    const next = !pluginsOpen;
    setPluginsOpen(next);
    if (
      next &&
      servers === null &&
      page?.projectId &&
      projectGeneration &&
      currentSession?.id &&
      currentSession.runtimeEpoch
    ) {
      void acpMcpDesktop
        .read({
          projectId: page.projectId,
          projectGeneration: String(projectGeneration) as ProjectGeneration,
          chatId: page.chatId,
          sessionId: currentSession.id,
          runtimeEpoch: currentSession.runtimeEpoch,
        })
        .then((inv) => setServers(inv.servers))
        .catch(() => setServers([]));
    }
  };

  return (
    <nav className="agent-overview__quick-nav" aria-label="Workspace tools">
      <button
        type="button"
        className="agent-overview__quick-row"
        onClick={() => finish(() => launch("changes", chatId))}
      >
        <FileDiff size={14} aria-hidden="true" />
        <span>Changes</span>
        <span className="agent-overview__quick-row-tail">
          {added > 0 || removed > 0 ? (
            <span className="agent-overview__diff-stats">
              {added > 0 ? <span data-s="+">+{added}</span> : null}
              {added > 0 && removed > 0 ? " " : null}
              {removed > 0 ? <span data-s="-">-{removed}</span> : null}
            </span>
          ) : changesCount > 0 ? (
            <span>{changesCount}</span>
          ) : null}
        </span>
      </button>
      <button
        type="button"
        className="agent-overview__quick-row"
        onClick={() => finish(() => launch("files", chatId))}
      >
        <Files size={14} aria-hidden="true" />
        <span>Files</span>
      </button>
      <button
        type="button"
        className="agent-overview__quick-row"
        onClick={() => finish(() => launch("terminal", chatId))}
      >
        <svg
          width="14"
          height="14"
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.6"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="M3 5l3.5 3L3 11" />
          <path d="M8.5 11H13" />
        </svg>
        <span>Terminal</span>
      </button>
      <button
        type="button"
        className="agent-overview__quick-row"
        aria-expanded={pluginsOpen}
        onClick={togglePlugins}
      >
        <svg
          width="14"
          height="14"
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="M6 2v4M10 2v4M4 6h8v2a4 4 0 0 1-8 0V6Z" />
          <path d="M8 12v2" />
        </svg>
        <span>Plugins / MCP</span>
        <span className="agent-overview__quick-row-tail" aria-hidden="true">
          <ChevronRight size={13} />
        </span>
      </button>
      {pluginsOpen ? (
        <div
          className="agent-overview__mcp-list"
          role="region"
          aria-label="Connected MCP servers"
        >
          {servers === null ? (
            <span className="agent-overview__mcp-row">
              No active session MCP servers.
            </span>
          ) : servers.length === 0 ? (
            <span className="agent-overview__mcp-row">
              No MCP servers connected.
            </span>
          ) : (
            servers.slice(0, 12).map((server) => (
              <div key={server.name} className="agent-overview__mcp-row">
                <span>{server.title || server.name}</span>
                <span>{server.connection}</span>
              </div>
            ))
          )}
        </div>
      ) : null}
    </nav>
  );
}
