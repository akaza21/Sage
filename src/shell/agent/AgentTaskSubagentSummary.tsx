import type { AcpChatPage } from "../../domain/acp/acpProjection";
import "./agent-subagent-summary.css";
import {
  liveAgent,
  type RecentAgent,
} from "../artifacts/agentArtifactTabPresentation";
import { SubagentResourceRows } from "./SubagentResourceRows";

export function AgentTaskSubagentSummary({
  recentAgents,
  page,
  onSelect,
}: {
  recentAgents: readonly RecentAgent[];
  page?: AcpChatPage | null;
  onSelect: () => void;
}) {
  const working = recentAgents.filter((agent) =>
    liveAgent(agent.status),
  ).length;
  const done = recentAgents.filter((agent) => agent.status === "done").length;
  return (
    <section
      aria-label="Subagents"
      title="The latest 128 subagents found in the latest 256 items of the latest 128 turns"
    >
      <strong
        className="agent-overview__heading"
        role="heading"
        aria-level={3}
        aria-label="Subagents"
      >
        Subagents
        <span
          className="agent-overview__badge"
          aria-label={`Subagents count: ${recentAgents.length}`}
        >
          {recentAgents.length}
        </span>
      </strong>
      <span className="sr-only">
        <span aria-label={`Recent subagents working: ${working}`}>
          {working} working
        </span>
        <span aria-label={`Recent subagents done: ${done}`}>{done} done</span>
      </span>
      <SubagentResourceRows
        agents={recentAgents}
        page={page}
        onSelect={onSelect}
      />
    </section>
  );
}
