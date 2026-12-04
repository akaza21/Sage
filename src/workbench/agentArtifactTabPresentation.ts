import type { AcpChatPage } from "../domain/acpProjection";
import type { AgentArtifactOwner } from "../domain/agentArtifact";
import {
  attributedSubagentKey,
  type SubagentPaneTarget,
} from "../app/subagentPaneStore";
import { sameAgentArtifactOwner } from "../domain/agentArtifact";
import type { AcpItem, TurnProjection } from "../domain/acp";

const MAX_RESOURCE_TURNS = 128;
export const MAX_RECENT_RESOURCE_ITEMS = 256;
const MAX_RESOURCE_DETAILS_PER_ITEM = 32;
export const MAX_RESOURCE_ENTRIES = 128;

type AgentStatus =
  | "starting"
  | "working"
  | "done"
  | "stopped"
  | "failed"
  /** Its runtime is gone and nothing recorded how it ended. */
  | "unknown";
export type RecentAgent = {
  id: string;
  label: string;
  status: AgentStatus;
  agentKey?: string;
  target?: SubagentPaneTarget;
};

function childTarget(
  page: AcpChatPage,
  sessionId: AgentArtifactOwner["sessionId"],
  item: Extract<AcpItem, { kind: "collaboration" }>,
  agentKey: string,
): SubagentPaneTarget | undefined {
  const owner = { projectId: page.projectId, chatId: page.chatId, sessionId };
  return sameAgentArtifactOwner(owner, item) &&
    attributedSubagentKey(item, [agentKey]) === agentKey
    ? { owner, itemId: item.id, agentKey }
    : undefined;
}

export function liveAgent(status: AgentStatus | undefined) {
  return status === "starting" || status === "working";
}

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

function agentStatus(state: string | undefined): AgentStatus | null {
  return (state && AGENT_STATUS[state]) || null;
}

/** The newest turns, holding at most a bounded number of items, oldest first. */
export function recentResourceTurns(page: AcpChatPage): TurnProjection[] {
  let remainingItems = MAX_RECENT_RESOURCE_ITEMS;
  const recentTurns = [];
  for (const turn of page.turns.slice(-MAX_RESOURCE_TURNS).reverse()) {
    if (remainingItems === 0) break;
    const items = turn.items.slice(-remainingItems);
    remainingItems -= items.length;
    recentTurns.push(
      items.length === turn.items.length ? turn : { ...turn, items },
    );
  }
  return recentTurns.reverse();
}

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
        const states = (payload.agentStates ?? []).slice(
          0,
          MAX_RESOURCE_DETAILS_PER_ITEM,
        );
        if (operation === "spawnAgent") {
          for (const [index, key] of keys
            .slice(0, MAX_RESOURCE_DETAILS_PER_ITEM)
            .entries()) {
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

export function countBackgroundActivities(
  page: AcpChatPage | null | undefined,
): number {
  const list = (
    page?.sessionSurface as
      | {
          activities?: { kind?: string; state?: string; stoppable?: boolean }[];
        }
      | undefined
  )?.activities;
  return (
    list?.filter(
      (a) =>
        a.kind === "backgroundTask" ||
        (a.kind === "subagent" && a.state === "running" && a.stoppable),
    ).length ?? 0
  );
}
