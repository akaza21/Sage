import type {
  ProjectChatSearchGateway,
  ProjectChatSearchRequest,
  ProjectChatSearchResponse,
} from "./chatSearchDomain";
import {
  CHAT_SEARCH_ALL_FOLDERS_ID,
  MAX_CHAT_SEARCH_RESULTS,
} from "./chatSearchScope";
import { MAX_AGENT_RAIL_PROJECTS } from "../../domain/projectNameOption";
import { boundedError } from "../../domain/errors";
import type {
  ChatSearchFanoutPick,
  ChatSearchFanoutView,
} from "./chatSearchFanout";

export const MAX_CHAT_SEARCH_FANOUT_FOLDERS = 8;

export function isChatSearchFanout(id: string) {
  return id === CHAT_SEARCH_ALL_FOLDERS_ID;
}

export function chatSearchFanoutFolderIds(
  options: ReadonlyArray<{ id: string }>,
): string[] {
  const next: string[] = [];
  for (const folder of options) {
    if (
      typeof folder.id !== "string" ||
      folder.id.length === 0 ||
      folder.id.length > 512 ||
      isChatSearchFanout(folder.id)
    ) {
      continue;
    }
    next.push(folder.id);
    if (next.length >= MAX_CHAT_SEARCH_FANOUT_FOLDERS) break;
  }
  return next;
}
function mergePage(
  current: ChatSearchFanoutPick[],
  page: ProjectChatSearchResponse,
) {
  const candidates = [
    ...current,
    ...page.results.map((result) => ({ ...result, projectId: page.projectId })),
  ];
  candidates.sort(
    (left, right) => (right.updatedAt ?? 0) - (left.updatedAt ?? 0),
  );
  return {
    results: candidates.slice(0, MAX_CHAT_SEARCH_RESULTS),
    hasMore: page.hasMore || candidates.length > MAX_CHAT_SEARCH_RESULTS,
  };
}

export function mergeChatSearchFanout(
  pages: ReadonlyArray<ProjectChatSearchResponse>,
  visited: number,
  listed: number,
) {
  let results: ChatSearchFanoutPick[] = [];
  let hasMore = visited < listed;
  for (const page of pages) {
    const merged = mergePage(results, page);
    results = merged.results;
    hasMore ||= merged.hasMore;
  }
  return { results, hasMore };
}

export async function searchChatFolders(args: {
  folderIds: ReadonlyArray<string>;
  privateFolderIds?: ReadonlyArray<string>;
  listedCount: number;
  projectGeneration: number;
  expectedTransitionEpoch: number;
  query: string;
  isCurrent?: () => boolean;
  validate?: (request: ProjectChatSearchRequest) => void;
  search: ProjectChatSearchGateway["search"];
}): Promise<Omit<ChatSearchFanoutView, "query">> {
  let results: ChatSearchFanoutPick[] = [];
  const errors: ChatSearchFanoutView["errors"] = [];
  let hasMore = false;
  let visited = 0;
  // Ownership comes from native unscopedChats, independently of public previews.
  const folderIds = [
    ...args.folderIds.slice(0, MAX_CHAT_SEARCH_FANOUT_FOLDERS),
    ...(args.privateFolderIds ?? []).slice(0, MAX_AGENT_RAIL_PROJECTS),
  ];
  for (const projectId of new Set(folderIds)) {
    if (isChatSearchFanout(projectId)) continue;
    if (args.isCurrent?.() === false) throw new Error("Chat search cancelled");
    const request: ProjectChatSearchRequest = {
      projectId,
      projectGeneration: args.projectGeneration,
      expectedTransitionEpoch: args.expectedTransitionEpoch,
      query: args.query,
    };
    args.validate?.(request);
    visited += 1;
    try {
      const page = await args.search(request);
      const merged = mergePage(results, page);
      results = merged.results;
      hasMore ||= merged.hasMore;
    } catch (error) {
      errors.push({ projectId, message: boundedError(error, 256, "utf8") });
    }
    if (args.isCurrent?.() === false) throw new Error("Chat search cancelled");
  }
  if (visited === 0) {
    throw new Error("Project chat search requires a valid project ID");
  }
  return { results, errors, hasMore: hasMore || visited < args.listedCount };
}

export async function runScopedChatSearch(args: {
  searchProjectId: string;
  folders: ReadonlyArray<{ id: string }>;
  privateFolders?: ReadonlyArray<{ id: string }>;
  projectGeneration: number;
  expectedTransitionEpoch: number;
  query: string;
  isCurrent?: () => boolean;
  validate?: (request: ProjectChatSearchRequest) => void;
  search: ProjectChatSearchGateway["search"];
}): Promise<ChatSearchFanoutView> {
  if (isChatSearchFanout(args.searchProjectId)) {
    const folderIds = chatSearchFanoutFolderIds(args.folders);
    let listedCount = 0;
    for (const folder of args.folders) {
      if (!isChatSearchFanout(folder.id)) listedCount += 1;
    }
    const merged = await searchChatFolders({
      folderIds,
      privateFolderIds: args.privateFolders
        ?.slice(0, MAX_AGENT_RAIL_PROJECTS)
        .map((folder) => folder.id),
      listedCount: listedCount + (args.privateFolders?.length ?? 0),
      projectGeneration: args.projectGeneration,
      expectedTransitionEpoch: args.expectedTransitionEpoch,
      query: args.query,
      isCurrent: args.isCurrent,
      validate: args.validate,
      search: args.search,
    });
    return {
      query: args.query,
      ...merged,
    };
  }
  return {
    query: args.query,
    ...(await searchChatFolders({
      ...args,
      folderIds: [args.searchProjectId],
      listedCount: 1,
    })),
  };
}
