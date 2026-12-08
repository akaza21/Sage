import { useWorkbenchStore } from "../../app/store";
import { readField } from "../../app/workbenchReads";
import type { WorkbenchTab } from "../../domain/chat";
import { markedGitState } from "../../domain/gitMutation";
import type { ResourceRef } from "../../domain/resource";

export const useCreateChat = /*#__PURE__*/ readField("createChat");

export function useHasGitRepository(enabled: boolean): boolean {
  return useWorkbenchStore((state) => {
    if (!enabled) {
      return false;
    }
    return state.repositories.roots.some((root) => root.state === "repository");
  });
}

export function useResourceHasGitMark(resource: ResourceRef): boolean {
  return useWorkbenchStore((state) => {
    const root = state.repositories.roots.find(
      (candidate) =>
        candidate.rootId === resource.rootId &&
        candidate.state === "repository",
    );
    if (!root) {
      return false;
    }
    return root.changes.some(
      (change) =>
        change.resource.relativePath === resource.relativePath &&
        markedGitState(change) !== null,
    );
  });
}

function parentSegments(relativePath: string): string[] {
  const normalized = relativePath.replace(/\\/gu, "/");
  const slash = normalized.lastIndexOf("/");
  if (slash <= 0) return [];
  return normalized.slice(0, slash).split("/").filter(Boolean);
}

/**
 * Computes the shortest unique trailing directory hint for tabs of the same
 * kind sharing an identical basename. Unique basenames receive no hint.
 */
export function disambiguateTabFolders(
  tabs: readonly WorkbenchTab[],
): ReadonlyMap<string, string> {
  const groups = new Map<string, WorkbenchTab[]>();
  for (const tab of tabs) {
    if (!tab.resource?.relativePath) continue;
    const key = `${tab.kind}\u0000${tab.title}`;
    const bucket = groups.get(key);
    if (bucket) bucket.push(tab);
    else groups.set(key, [tab]);
  }

  const hints = new Map<string, string>();
  for (const group of groups.values()) {
    if (group.length < 2) continue;
    const segmented = group.map((tab) => ({
      id: tab.id,
      segments: parentSegments(tab.resource!.relativePath),
    }));
    const maxDepth = Math.max(
      1,
      ...segmented.map((entry) => entry.segments.length),
    );
    for (const entry of segmented) {
      if (entry.segments.length === 0) continue;
      let chosen = entry.segments.join("/");
      for (let depth = 1; depth <= maxDepth; depth += 1) {
        const candidate = entry.segments.slice(-depth).join("/");
        const collision = segmented.some(
          (other) =>
            other.id !== entry.id &&
            other.segments.slice(-depth).join("/") === candidate,
        );
        if (!collision) {
          chosen = candidate;
          break;
        }
      }
      hints.set(entry.id, chosen);
    }
  }
  return hints;
}
