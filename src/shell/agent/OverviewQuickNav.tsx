import { useEffect, useState } from "react";
import { ChevronRight, FileDiff, Files } from "../../ui/leanIcons";
import type { AcpChatPage, ProjectGeneration } from "../../domain/acp";
import type { McpServer } from "../../domain/acp/acpMcp";
import { acpMcpDesktop } from "../../services/acpMcpDesktop";
import { useProjectGeneration } from "../../app/workbenchReads";
import type { OverviewSectionPreferences } from "../../services/overviewPreferences";
import type { AgentTool } from "./AgentToolsProvider";
import type { TaskChange } from "./taskResourceProjection";
import "./overview-extensions.css";
export { OverviewBackgroundTasks } from "./OverviewBackgroundTasks";
export { OverviewCustomizeMenu, OverviewHeader } from "./OverviewCustomizeMenu";
export { OverviewGoalsSection } from "./OverviewGoalsSection";
export { OverviewPullRequestsSection } from "./OverviewPullRequestsSection";

export function subscribeOverviewPanel(
  chatId: string,
  allowDock: boolean,
  onPrefs: (prefs: OverviewSectionPreferences) => void,
  onDocked: (docked: boolean) => void,
): () => void {
  let live = true;
  let dispose: (() => void) | undefined;
  void import("../../shared/state/overviewStore")
    .then((mod) => {
      if (live) {
        dispose = mod.subscribeOverviewPanel(
          chatId,
          allowDock,
          onPrefs,
          onDocked,
        );
      }
    })
    .catch(() => undefined);
  return () => {
    live = false;
    dispose?.();
  };
}

function sumDelta(changes: readonly TaskChange[]) {
  let added = 0;
  let removed = 0;
  for (const c of changes) {
    if (typeof c.additions === "number") added += c.additions;
    if (typeof c.deletions === "number") removed += c.deletions;
  }
  return { added, removed };
}

type McpLoadResult =
  | { scopeKey: string; kind: "error" }
  | { scopeKey: string; kind: "ready"; servers: readonly McpServer[] };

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
  const [mcpResult, setMcpResult] = useState<McpLoadResult | null>(null);
  const [retryNonce, setRetryNonce] = useState(0);
  const projectGeneration = useProjectGeneration();
  const { added, removed } = sumDelta(changes);
  const currentSession = page?.sessions.find(
    (s) => s.id === page.currentSessionId,
  );
  const hasSessionScope = Boolean(
    page?.projectId &&
    projectGeneration != null &&
    currentSession?.id &&
    currentSession.runtimeEpoch,
  );
  const scopeKey = `${chatId}:${currentSession?.id ?? ""}:${currentSession?.runtimeEpoch ?? ""}`;
  const activeResult = mcpResult?.scopeKey === scopeKey ? mcpResult : null;

  useEffect(() => {
    if (
      !pluginsOpen ||
      activeResult !== null ||
      !page?.projectId ||
      projectGeneration == null ||
      !currentSession?.id ||
      !currentSession.runtimeEpoch
    )
      return;
    let live = true;
    void acpMcpDesktop
      .read({
        projectId: page.projectId,
        projectGeneration: String(projectGeneration) as ProjectGeneration,
        chatId: page.chatId,
        sessionId: currentSession.id,
        runtimeEpoch: currentSession.runtimeEpoch,
      })
      .then((inv) => {
        if (live)
          setMcpResult({ scopeKey, kind: "ready", servers: inv.servers });
      })
      .catch(() => {
        if (live) setMcpResult({ scopeKey, kind: "error" });
      });
    return () => {
      live = false;
    };
  }, [
    pluginsOpen,
    scopeKey,
    retryNonce,
    activeResult,
    page?.projectId,
    page?.chatId,
    projectGeneration,
    currentSession?.id,
    currentSession?.runtimeEpoch,
  ]);

  const togglePlugins = () => {
    const next = !pluginsOpen;
    if (next && activeResult?.kind === "error") {
      setMcpResult(null);
      setRetryNonce((n) => n + 1);
    }
    setPluginsOpen(next);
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
          {!hasSessionScope ? (
            <span className="agent-overview__mcp-row">
              No active session MCP servers.
            </span>
          ) : activeResult === null ? (
            <span className="agent-overview__mcp-row">
              Loading MCP servers…
            </span>
          ) : activeResult.kind === "error" ? (
            <span className="agent-overview__mcp-row">
              Could not read MCP servers.
            </span>
          ) : activeResult.servers.length === 0 ? (
            <span className="agent-overview__mcp-row">
              No MCP servers connected.
            </span>
          ) : (
            activeResult.servers.slice(0, 12).map((server, idx) => (
              <div
                key={`${server.name}:${idx}`}
                className="agent-overview__mcp-row"
              >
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
