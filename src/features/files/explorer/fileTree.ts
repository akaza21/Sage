import type { ResourceState } from "../../../domain/resourceIdentity";
import type { PathGlobMatcher } from "../../../domain/pathGlobMatcher";
import { resourceKey } from "../../../domain/resourceIdentity";
import type { DirectoryListing, WorkspaceEntry } from "../../../domain/project";
import type { ResourceRef } from "../../../domain/resource";

/** High safety ceiling mirroring `sage_workspace::MAX_DIRECTORY_ENTRIES`; DOM stays bounded by virtualization. */
export const EXPLORER_ROW_LIMIT = 50_000;

export interface VisibleWorkspaceEntry extends WorkspaceEntry {
  depth: number;
}

export interface FlattenedFileTree {
  entries: VisibleWorkspaceEntry[];
  truncated: boolean;
}

export function flattenFileTree(
  root: ResourceRef,
  listings: Record<string, ResourceState<DirectoryListing>>,
  expanded: Record<string, boolean>,
  limit = EXPLORER_ROW_LIMIT,
  hideIgnored = false,
  excluded?: PathGlobMatcher,
): FlattenedFileTree {
  const entries: VisibleWorkspaceEntry[] = [];
  let truncated = false;

  function appendDirectory(resource: ResourceRef, depth: number) {
    const listing = listings[resourceKey(resource)];
    if (listing?.phase !== "ready") {
      return;
    }
    truncated ||= listing.value.truncated;
    for (const entry of listing.value.entries) {
      if (hideIgnored && entry.ignored) continue;
      if (excluded?.(entry.resource.relativePath)) continue;
      if (entries.length === limit) {
        truncated = true;
        return;
      }
      entries.push({ ...entry, depth });
      if (entry.kind === "directory" && expanded[resourceKey(entry.resource)]) {
        appendDirectory(entry.resource, depth + 1);
      }
    }
  }

  appendDirectory(root, 0);
  return { entries, truncated };
}

/** Matches `--editor-list-row-height: 22px` in `repository-sidebar-controls.css`. */
export const EXPLORER_ROW_HEIGHT = 22;
const EXPLORER_OVERSCAN = 12;
export const DEFAULT_EXPLORER_VIEWPORT_HEIGHT = 600;

export function computeExplorerVirtualWindow(
  count: number,
  scrollTop: number,
  viewportHeight: number,
  offsetTop: number,
) {
  if (count === 0) {
    return { start: 0, end: 0, paddingTop: 0, paddingBottom: 0 };
  }
  const height =
    viewportHeight > 0 ? viewportHeight : DEFAULT_EXPLORER_VIEWPORT_HEIGHT;
  const relTop = scrollTop - offsetTop;
  const relBottom = relTop + height;
  const buffer = EXPLORER_OVERSCAN * EXPLORER_ROW_HEIGHT;
  const totalHeight = count * EXPLORER_ROW_HEIGHT;
  if (relBottom < -buffer || relTop > totalHeight + buffer) {
    return { start: 0, end: 0, paddingTop: 0, paddingBottom: totalHeight };
  }
  const start = Math.max(
    0,
    Math.floor(relTop / EXPLORER_ROW_HEIGHT) - EXPLORER_OVERSCAN,
  );
  const end = Math.min(
    count,
    Math.ceil(relBottom / EXPLORER_ROW_HEIGHT) + EXPLORER_OVERSCAN,
  );
  return {
    start,
    end,
    paddingTop: start * EXPLORER_ROW_HEIGHT,
    paddingBottom: Math.max(0, (count - end) * EXPLORER_ROW_HEIGHT),
  };
}
