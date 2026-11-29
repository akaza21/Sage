import type { AgentRailChat, SessionStatus } from "../domain/workbench";
import {
  sessionRailLive,
  sessionRailStatusLabel,
  type RailAttention,
} from "../features/chat/acp/sessionRail";

export const AGENT_RAIL_ORGANIZE_MODES = ["project", "list"] as const;
export type AgentRailOrganizeMode = (typeof AGENT_RAIL_ORGANIZE_MODES)[number];

export const AGENT_RAIL_ORDERINGS = ["recency", "manual"] as const;
export type AgentRailOrdering = (typeof AGENT_RAIL_ORDERINGS)[number];

export const AGENT_RAIL_PROJECT_SORTS = ["custom", "name", "recent"] as const;
export type AgentRailProjectSort = (typeof AGENT_RAIL_PROJECT_SORTS)[number];

export const AGENT_RAIL_CHAT_FILTERS = ["all", "unread", "active"] as const;
export type AgentRailChatFilter = (typeof AGENT_RAIL_CHAT_FILTERS)[number];

export type AgentRailTrailingStateKind =
  "failed" | "waiting" | "working" | "recovering" | "unread";

export interface AgentRailTrailingState {
  kind: AgentRailTrailingStateKind;
  label: string;
}

export function agentRailTrailingState(input: {
  status?: SessionStatus;
  unread: boolean;
  attention?: RailAttention;
}): AgentRailTrailingState | null {
  if (input.status === "failed" || sessionRailLive(input.status)) {
    return {
      kind: input.status as AgentRailTrailingStateKind,
      label: sessionRailStatusLabel(input.status, input.attention),
    };
  }
  return input.unread ? { kind: "unread", label: "Unread" } : null;
}

export function compareAgentRailViewChats(
  left: AgentRailChat,
  right: AgentRailChat,
  ordering: AgentRailOrdering,
): number {
  if (ordering === "manual") return left.position - right.position;
  return (
    (right.updatedAt ?? 0) - (left.updatedAt ?? 0) ||
    left.position - right.position
  );
}

export function matchesAgentRailFilter(
  chat: AgentRailChat,
  filter: AgentRailChatFilter,
  readMarks: ReadonlyMap<string, number>,
): boolean {
  if (filter === "all") return true;
  if (filter === "active") return sessionRailLive(chat.status);
  return (chat.updatedAt ?? 0) > (readMarks.get(chat.id) ?? 0);
}

export function orderAgentRailProjects<
  T extends { name: string; chats: readonly AgentRailChat[] },
>(projects: readonly T[], sort: AgentRailProjectSort): T[] {
  if (sort === "name") {
    return [...projects].sort((a, b) => a.name.localeCompare(b.name));
  }
  if (sort === "recent") {
    const latest = (group: T) =>
      group.chats.reduce((max, chat) => Math.max(max, chat.updatedAt ?? 0), 0);
    return [...projects].sort((a, b) => latest(b) - latest(a));
  }
  return [...projects];
}
