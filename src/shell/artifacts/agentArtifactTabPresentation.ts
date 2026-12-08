import type { AcpChatPage } from "../../domain/acp/acpProjection";
import type { AgentArtifactOwner } from "../../domain/agentArtifact";
import {
  attributedSubagentKey,
  type SubagentPaneTarget,
} from "../../shared/state/subagentPaneStore";
import { sameAgentArtifactOwner } from "../../domain/agentArtifact";
import type { AcpItem } from "../../domain/acp";
import { recentResourceTurns } from "../agent/agentOverviewCounts";
export {
  countBackgroundActivities,
  recentResourceTurns,
} from "../agent/agentOverviewCounts";

export const MAX_RECENT_RESOURCE_ITEMS = 256;
export const MAX_RESOURCE_ENTRIES = 128;

type AgentStatus =
  "starting" | "working" | "done" | "stopped" | "failed" | "unknown";
export type RecentAgent = {
  id: string;
  label: string;
  status: AgentStatus;
  agentKey?: string;
  target?: SubagentPaneTarget;
};

const childTarget = (
  page: AcpChatPage,
  sessionId: AgentArtifactOwner["sessionId"],
  item: Extract<AcpItem, { kind: "collaboration" }>,
  agentKey: string,
): SubagentPaneTarget | undefined => {
  const owner = { projectId: page.projectId, chatId: page.chatId, sessionId };
  return sameAgentArtifactOwner(owner, item) &&
    attributedSubagentKey(item, [agentKey]) === agentKey
    ? { owner, itemId: item.id, agentKey }
    : undefined;
};

export const liveAgent = (s: AgentStatus | undefined) =>
  s === "starting" || s === "working";

const AGENT_STATUS: Record<string, AgentStatus> = {
  pendingInit: "starting",
  pending: "working",
  inProgress: "working",
  waitingForApproval: "working",
  running: "working",
  completed: "done",
  shutdown: "stopped",
  interrupted: "stopped",
  cancelled: "stopped",
  declined: "stopped",
  errored: "failed",
  failed: "failed",
  notFound: "failed",
  unknown: "unknown",
};
const NATIVE_STATUS: Record<string, AgentStatus> = {
  started: "working",
  completed: "done",
  interrupted: "stopped",
};
const agentStatus = (s: string | undefined): AgentStatus | null =>
  (s && AGENT_STATUS[s]) || null;

/**
 * The chat's recent subagents, one per spawn invocation, by their latest
 * parent row. A spawn row that shows a child in its recorded current state
 * fixes that status; later rows are earlier reports of the child.
 */
export function projectRecentAgents(
  page: AcpChatPage | null,
  chatId: string | null,
): RecentAgent[] {
  if (!page || page.chatId !== chatId) return [];
  const agents = new Map<string, RecentAgent>();
  const latestInvocation = new Map<string, string>();
  const current = new Set<string>();
  for (const turn of recentResourceTurns(page)) {
    const sid = `${turn.sessionId}\0`;
    for (const item of turn.items) {
      if (item.kind === "collaboration") {
        const { payload } = item;
        const { agentKey, operation, receiverLabels } = payload;
        const keys = payload.agentKeys ?? [];
        if (operation !== "spawnAgent" && agentKey) {
          const scopedKey = sid + agentKey;
          const invocation = latestInvocation.get(scopedKey);
          const agent = invocation ? agents.get(invocation) : null;
          const target = childTarget(page, turn.sessionId, item, agentKey);
          const label = payload.label?.trim();
          const next = operation ? NATIVE_STATUS[operation] : undefined;
          if (invocation && agent) {
            agents.set(invocation, {
              ...agent,
              ...(target && {
                target,
                label:
                  agent.label === "Subagent" && label ? label : agent.label,
              }),
              status:
                current.has(invocation) || !next
                  ? agent.status
                  : next === "stopped" || liveAgent(agent.status)
                    ? next
                    : agent.status,
            });
          } else if (!keys.length && next) {
            const id = `${item.id}:${agentKey}`;
            latestInvocation.set(scopedKey, id);
            agents.set(id, {
              id,
              label: label || "Subagent",
              status: next,
              agentKey,
              ...(target && { target }),
            });
          }
        }
        const states = (payload.agentStates ?? []).slice(0, 32);
        if (operation === "spawnAgent") {
          for (const [index, key] of keys.slice(0, 32).entries()) {
            const invocation = `${item.id}:${key}`;
            latestInvocation.set(sid + key, invocation);
            if (payload.currentAgents?.includes(key)) current.add(invocation);
            const status = agentStatus(states.find(([a]) => a === key)?.[1]);
            const target = childTarget(page, turn.sessionId, item, key);
            if (status)
              agents.set(invocation, {
                id: invocation,
                label: receiverLabels[index]?.trim() || "Subagent",
                status,
                agentKey: key,
                ...(target && { target }),
              });
          }
        } else {
          for (const [key, state] of states) {
            const invocation = latestInvocation.get(sid + key);
            if (!invocation || current.has(invocation)) continue;
            const agent = agents.get(invocation);
            const status = agentStatus(state);
            // A terminal child never returns to working without a new spawn.
            if (
              status &&
              (!agent || liveAgent(agent.status) || !liveAgent(status))
            )
              agents.set(invocation, {
                ...agent,
                id: invocation,
                label:
                  receiverLabels[keys.indexOf(key)]?.trim() ||
                  agent?.label ||
                  "Subagent",
                status,
                agentKey: key,
              });
          }
        }
      } else if (
        item.kind === "toolCall" &&
        item.payload.presentation.kind === "subagent"
      ) {
        const status = agentStatus(item.toolState);
        if (status)
          agents.set(item.id, {
            id: item.id,
            label: item.payload.presentation.label,
            status,
          });
      }
    }
  }
  return [...agents.values()].slice(-MAX_RESOURCE_ENTRIES);
}
