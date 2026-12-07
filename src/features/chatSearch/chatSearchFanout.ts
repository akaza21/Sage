import type { ProjectChatSearchResult } from "./chatSearchDomain";
import type { ProjectSummary } from "../../domain/workbench";
import { MAX_AGENT_RAIL_PROJECTS } from "../../domain/projectNameOption";
import { projectLabel } from "../../domain/project";
import {
  CHAT_SEARCH_ALL_FOLDERS_ID,
  type ChatSearchFolderOption,
  type ChatSearchScope,
} from "./chatSearchScope";

export { CHAT_SEARCH_ALL_FOLDERS_ID };

export function admitChatSearchFolder(
  folders: ReadonlyArray<ChatSearchFolderOption>,
  requestedId: string | undefined,
  fallbackId: string,
): string {
  if (requestedId && folders.some((folder) => folder.id === requestedId)) {
    return requestedId;
  }
  return fallbackId;
}

export function chatSearchFolderOptions(
  projects: ReadonlyArray<{ id: string; name: string }>,
  hasPrivateChats = false,
): ChatSearchFolderOption[] {
  const next: ChatSearchFolderOption[] = [];
  const limit = Math.min(projects.length, MAX_AGENT_RAIL_PROJECTS);
  for (let index = 0; index < limit; index += 1) {
    const project = projects[index];
    if (
      !project ||
      typeof project.id !== "string" ||
      project.id.length === 0 ||
      project.id.length > 512
    ) {
      continue;
    }
    const name = projectLabel(project.name);
    next.push({ id: project.id, name });
  }
  if (next.length === 0 && !hasPrivateChats) return next;
  return [{ id: CHAT_SEARCH_ALL_FOLDERS_ID, name: "All folders" }, ...next];
}

export function matchesChatSearchScope(
  state: {
    project: ProjectSummary | null;
    projectGeneration: number;
    nativeTransitionEpoch: number;
    projectTransitioning: boolean;
  },
  scope: ChatSearchScope,
) {
  return (
    !state.projectTransitioning &&
    state.project?.id === scope.activeProjectId &&
    state.projectGeneration === scope.projectGeneration &&
    state.nativeTransitionEpoch === scope.transitionEpoch
  );
}

export interface ChatSearchFanoutPick extends ProjectChatSearchResult {
  projectId: string;
}

export interface ChatSearchFanoutView {
  query: string;
  results: ChatSearchFanoutPick[];
  hasMore: boolean;
  errors: { projectId: string; message: string }[];
}
