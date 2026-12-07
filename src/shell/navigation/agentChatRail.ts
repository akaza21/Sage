import { projectNameOption } from "../../domain/projectNameOption";
import { MAX_AGENT_RAIL_PROJECTS } from "../../domain/projectNameOption";
import { projectLabel } from "../../domain/project";
import type { ArchivedChatSummary } from "../../domain/chat";
import type { AgentRailChat, ProjectListItem } from "../../domain/project";
import {
  compareAgentRailViewChats,
  type AgentRailOrdering,
} from "./agentRailStatusView";

export { MAX_AGENT_RAIL_PROJECTS } from "../../domain/projectNameOption";

const MAX_AGENT_CHAT_MOVE_DESTINATIONS = 32;
// A foreign project arrives with its first eight chats by last update and its
// first eight by manual order, so either sort previews the right chats.
export const MAX_AGENT_RAIL_CHATS_PER_PROJECT = 16;
export const MAX_AGENT_RAIL_PROJECT_PREVIEW_CHATS = 5;
export const MAX_AGENT_RAIL_CURRENT_CHATS = 64;
export const MAX_AGENT_RAIL_PIN_IDS = 64;
export const MAX_AGENT_RAIL_RECENT_CHATS = 8;
const MAX_AGENT_RAIL_RECENT_CANDIDATES = 64;
const MAX_AGENT_RAIL_ARCHIVED_PER_PROJECT = 64;
const UNKNOWN_PROJECT_NAME = "Unknown project";

export interface AgentRailProjectGroup {
  isInternal?: boolean;
  id: string;
  name: string;
  rootCount: number;
  subtitle?: string;
  accessibleLabel?: string;
  chats: AgentRailChat[];
  archived: ArchivedChatSummary[];
  truncated: boolean;
  totalChatCount?: number;
}

function admittedProjectId(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 && value.length <= 512
    ? value
    : null;
}

function admitAgentRailChat(
  value: Partial<AgentRailChat> | null | undefined,
): AgentRailChat | null {
  const id = admittedProjectId(value?.id);
  if (!id || typeof value?.title !== "string") return null;
  const position =
    typeof value.position === "number" && Number.isFinite(value.position)
      ? value.position
      : 0;
  return {
    id,
    title: value.title,
    pinned: value.pinned === true,
    position,
    ...(value.status ? { status: value.status } : {}),
    ...(typeof value.updatedAt === "number" && Number.isFinite(value.updatedAt)
      ? { updatedAt: value.updatedAt }
      : {}),
    ...(typeof value.finishedAt === "number" &&
    Number.isSafeInteger(value.finishedAt) &&
    value.finishedAt > 0
      ? { finishedAt: value.finishedAt }
      : {}),
  };
}

function admitRailChats(
  chats: ReadonlyArray<Partial<AgentRailChat>> | undefined,
  limit: number,
): { chats: AgentRailChat[]; overflow: boolean } {
  const next: AgentRailChat[] = [];
  let overflow = false;
  const source = chats ?? [];
  const scanLimit = Math.min(source.length, limit + 1);
  for (let index = 0; index < scanLimit; index += 1) {
    const chat = source[index];
    const admitted = admitAgentRailChat(chat);
    if (!admitted) continue;
    if (next.length >= limit) {
      overflow = true;
      break;
    }
    next.push(admitted);
  }
  return { chats: next, overflow };
}

export function groupAgentRailProjects(input: {
  projects: ReadonlyArray<ProjectListItem>;
  currentProjectId: string | null;
  currentChats: ReadonlyArray<Partial<AgentRailChat>>;
  isInternal?: boolean;
}): AgentRailProjectGroup[] {
  const groups: AgentRailProjectGroup[] = [];
  const currentProjectId = admittedProjectId(input.currentProjectId);
  const listed = input.projects.slice(0, MAX_AGENT_RAIL_PROJECTS);
  const tailProject = input.projects[MAX_AGENT_RAIL_PROJECTS];
  if (
    currentProjectId &&
    listed.length === MAX_AGENT_RAIL_PROJECTS &&
    tailProject?.id === currentProjectId &&
    !listed.some((project) => project.id === currentProjectId)
  ) {
    listed[MAX_AGENT_RAIL_PROJECTS - 1] = tailProject;
  }
  let currentIncluded = false;
  for (const project of listed) {
    const id = admittedProjectId(project?.id);
    if (!id || !project) continue;
    const current = id === currentProjectId;
    currentIncluded ||= current;
    const source = current
      ? admitRailChats(input.currentChats, MAX_AGENT_RAIL_CURRENT_CHATS)
      : admitRailChats(
          project.railChats,
          input.isInternal
            ? MAX_AGENT_RAIL_CURRENT_CHATS
            : MAX_AGENT_RAIL_CHATS_PER_PROJECT,
        );
    const name = projectLabel(project.name);
    const identity = projectNameOption(project, listed);
    groups.push({
      isInternal: input.isInternal,
      id,
      name,
      rootCount: project.rootCount,
      subtitle: identity.subtitle,
      accessibleLabel: identity.accessibleLabel,
      chats: source.chats.sort(compareAgentRailChats),
      archived: current
        ? []
        : admitArchivedChats(
            project.railArchived,
            MAX_AGENT_RAIL_ARCHIVED_PER_PROJECT,
          ),
      truncated:
        source.overflow || (!current && project.railChatsTruncated === true),
    });
  }

  if (
    !currentIncluded &&
    currentProjectId &&
    groups.length < MAX_AGENT_RAIL_PROJECTS
  ) {
    const source = admitRailChats(
      input.currentChats,
      MAX_AGENT_RAIL_CURRENT_CHATS,
    );
    if (source.chats.length > 0) {
      groups.push({
        isInternal: input.isInternal,
        id: currentProjectId,
        name: UNKNOWN_PROJECT_NAME,
        rootCount: 0,
        chats: source.chats.sort(compareAgentRailChats),
        archived: [],
        truncated: source.overflow,
      });
    }
  }
  return groups;
}

function admitArchivedChats(
  chats: ReadonlyArray<Partial<ArchivedChatSummary>> | undefined,
  limit: number,
): ArchivedChatSummary[] {
  const next: ArchivedChatSummary[] = [];
  for (const chat of chats ?? []) {
    const id = admittedProjectId(chat?.id);
    if (
      !id ||
      typeof chat.title !== "string" ||
      chat.title.length === 0 ||
      chat.title.length > 1024
    ) {
      continue;
    }
    if (next.length >= limit) break;
    next.push({ id, title: chat.title });
  }
  return next;
}

export interface AgentRailChatItem {
  isInternal?: boolean;
  projectId: string;
  projectName: string;
  projectChatCount: number;
  chat: AgentRailChat;
}

export interface AgentRailSections {
  pinned: AgentRailChatItem[];
  projects: AgentRailProjectGroup[];
  recent: AgentRailChatItem[];
  unscoped: AgentRailProjectGroup[];
  all: AgentRailChatItem[];
  /** Where Chat search continues when "In one list" cannot hold every chat. */
  allOverflowProjectId: string | null;
}

export function deriveAgentRailSections(
  groups: ReadonlyArray<AgentRailProjectGroup>,
  chatCountByProjectId?: Readonly<Record<string, number>>,
  ordering: AgentRailOrdering = "recency",
  activeChatId: string | null = null,
): AgentRailSections {
  const pinned: AgentRailChatItem[] = [];
  const unpinned: AgentRailChatItem[] = [];
  const recentCandidates: AgentRailChatItem[] = [];
  const projects: AgentRailProjectGroup[] = [];

  for (const group of groups) {
    const projectChats: AgentRailChat[] = [];
    const projectChatCount =
      chatCountByProjectId?.[group.id] ??
      group.totalChatCount ??
      group.chats.length;
    const chats =
      ordering === "manual"
        ? group.chats
            .slice()
            .sort((left, right) => left.position - right.position)
        : group.chats;
    for (const chat of chats) {
      const item = {
        isInternal: group.isInternal,
        projectId: group.id,
        projectName: group.name,
        projectChatCount,
        chat,
      };
      if (chat.pinned && pinned.length < MAX_AGENT_RAIL_PIN_IDS) {
        pinned.push(item);
      } else {
        projectChats.push(chat);
        unpinned.push(item);
      }
      if (
        !chat.pinned &&
        typeof chat.updatedAt === "number" &&
        Number.isFinite(chat.updatedAt) &&
        chat.updatedAt > 0 &&
        group.isInternal
      )
        recentCandidates.push(item);
    }
    if (
      !group.isInternal &&
      (group.rootCount ||
        group.name !== "Local" ||
        projectChats.length ||
        group.archived.length)
    )
      projects.push({
        ...group,
        chats: projectChats,
        totalChatCount: projectChatCount,
      });
  }

  recentCandidates.sort((left, right) =>
    compareAgentRailViewChats(left.chat, right.chat, "recency"),
  );
  if (ordering === "recency") {
    unpinned.sort((left, right) =>
      compareAgentRailViewChats(left.chat, right.chat, ordering),
    );
  }
  const all = retainActiveChat(
    unpinned,
    MAX_AGENT_RAIL_RECENT_CANDIDATES,
    unpinned.find((item) => item.chat.id === activeChatId),
  );
  return {
    pinned,
    projects,
    unscoped: groups.filter((group) => group.isInternal),
    recent: recentCandidates.slice(0, MAX_AGENT_RAIL_RECENT_CANDIDATES),
    all,
    allOverflowProjectId:
      unpinned[MAX_AGENT_RAIL_RECENT_CANDIDATES]?.projectId ??
      groups.find((group) => group.truncated)?.id ??
      null,
  };
}

type AgentChatMoveKind = "folder" | "local";

export interface AgentChatMoveDestination {
  id: string;
  name: string;
  kind: AgentChatMoveKind;
}

function retainActiveChat<T>(
  list: T[],
  limit: number,
  active: T | undefined,
): T[] {
  const slice = list.slice(0, limit);
  if (active && !slice.includes(active)) slice[slice.length - 1] = active;
  return slice;
}

export function agentChatMoveDestinations(
  projects: ReadonlyArray<{ id: string; name: string; rootCount: number }>,
  currentProjectId: string | null,
): AgentChatMoveDestination[] {
  const next: AgentChatMoveDestination[] = [];
  for (const project of projects.slice(0, MAX_AGENT_CHAT_MOVE_DESTINATIONS)) {
    if (
      !project ||
      !admittedProjectId(project.id) ||
      project.id === currentProjectId
    ) {
      continue;
    }
    const name = projectLabel(project.name);
    next.push({
      id: project.id,
      name,
      kind: project.rootCount === 0 ? "local" : "folder",
    });
  }
  return next;
}

export function compareAgentRailChats(
  left: { pinned: boolean; position: number },
  right: { pinned: boolean; position: number },
): number {
  if (left.pinned !== right.pinned) return left.pinned ? -1 : 1;
  return left.position - right.position;
}

export function visibleProjectChats(
  chats: ReadonlyArray<AgentRailChat>,
  activeId: string | null,
  ordering: AgentRailOrdering,
  expanded: boolean,
): AgentRailChat[] {
  const sorted = chats
    .slice()
    .sort((left, right) => compareAgentRailViewChats(left, right, ordering));
  if (expanded) return sorted;
  return retainActiveChat(
    sorted,
    MAX_AGENT_RAIL_PROJECT_PREVIEW_CHATS,
    sorted.find((chat) => chat.id === activeId),
  );
}
