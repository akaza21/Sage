import type { KeyboardEvent } from "react";

import { ChevronDown, ChevronRight } from "../../ui/leanIcons";
import { WorkbenchFileKindIcon as FileKindIcon } from "../../shared/state/workbenchSlots";
import {
  highlightPreview,
  searchResultFileName,
} from "./workspaceSearchHighlight";
import type { WorkspaceSearchMatch } from "./workspaceSearchDomain";
import type * as ReplaceParts from "./WorkspaceReplaceParts";
import type { ReplaceContext } from "./WorkspaceReplaceParts";

let replaceParts: typeof ReplaceParts | undefined;

export const loadedReplaceParts = () => replaceParts;

export const loadReplace = () =>
  import("./WorkspaceReplaceParts").then((parts) => (replaceParts = parts));

export const preloadReplace = () => void loadReplace().catch(() => undefined);

export function preloadReplaceWhenIdle() {
  if (typeof window.requestIdleCallback === "function") {
    const handle = window.requestIdleCallback(preloadReplace, {
      timeout: 2000,
    });
    return () => window.cancelIdleCallback(handle);
  }
  const timer = setTimeout(preloadReplace, 2000);
  return () => clearTimeout(timer);
}

type LoadedReplaceParts = NonNullable<ReturnType<typeof loadedReplaceParts>>;

interface WorkspaceSearchResultsProps {
  groups: readonly (readonly [string, WorkspaceSearchMatch[]])[];
  collapsedPaths: ReadonlySet<string>;
  onToggleCollapse: (key: string) => void;
  rootNames: ReadonlyMap<string, string>;
  replace: ReplaceContext | undefined;
  parts: LoadedReplaceParts | undefined;
  query: string;
  caseSensitive: boolean;
  wholeWord: boolean;
  useRegex: boolean;
  onOpenMatch: (match: WorkspaceSearchMatch) => void;
  onMatchKeyDown: (
    event: KeyboardEvent<HTMLButtonElement>,
    match: WorkspaceSearchMatch,
  ) => void;
}

/** Renders grouped file and match rows for the Workspace Search sidebar. */
export function WorkspaceSearchResults({
  groups,
  collapsedPaths,
  onToggleCollapse,
  rootNames,
  replace,
  parts,
  query,
  caseSensitive,
  wholeWord,
  useRegex,
  onOpenMatch,
  onMatchKeyDown,
}: WorkspaceSearchResultsProps) {
  return (
    <div
      className={
        replace
          ? "workspace-search__results workspace-replace"
          : "workspace-search__results"
      }
      role="list"
    >
      {groups.map(([key, fileMatches]) => {
        const first = fileMatches[0];
        const collapsed = collapsedPaths.has(key);
        const relativePath = first.resource.relativePath;
        const fileName = searchResultFileName(relativePath) || relativePath;
        const directory = relativePath
          .slice(0, Math.max(0, relativePath.length - fileName.length))
          .replace(/[\\/]$/, "");
        const rootName = rootNames.get(first.resource.rootId) ?? "Root";
        return (
          <section className="workspace-search__file-group" key={key}>
            <button
              className="workspace-search__file-heading"
              type="button"
              aria-expanded={!collapsed}
              aria-label={`${collapsed ? "Expand" : "Collapse"} results for ${relativePath}`}
              title={relativePath}
              onClick={() => onToggleCollapse(key)}
            >
              {collapsed ? (
                <ChevronRight size={14} aria-hidden="true" />
              ) : (
                <ChevronDown size={14} aria-hidden="true" />
              )}
              <FileKindIcon path={relativePath} entryKind="file" />
              <span className="workspace-search__file-identity">
                <strong>{fileName}</strong>
                <span>
                  {directory ? `${rootName} › ${directory}` : rootName}
                </span>
              </span>
              <span className="workspace-search__file-count">
                {fileMatches.length}
              </span>
            </button>
            {replace && parts && (
              <parts.ReplaceFileAction
                context={replace}
                resource={first.resource}
              />
            )}
            {!collapsed
              ? fileMatches.map((match, index) => (
                  <div
                    key={`${match.lineNumber}:${match.columnNumber}:${index}`}
                    role="listitem"
                  >
                    <button
                      className="workspace-search__result"
                      type="button"
                      aria-label={`Open ${match.resource.relativePath} at line ${match.lineNumber}, column ${match.columnNumber}`}
                      onClick={() => onOpenMatch(match)}
                      onKeyDown={(event) => onMatchKeyDown(event, match)}
                    >
                      <span className="workspace-search__preview">
                        {highlightPreview(
                          match.preview,
                          query,
                          caseSensitive,
                          wholeWord,
                          fileMatches
                            .slice(0, index)
                            .filter(
                              (candidate) =>
                                candidate.lineNumber === match.lineNumber,
                            ).length,
                          useRegex,
                        )}
                      </span>
                      <span className="workspace-search__position">
                        {match.lineNumber}:{match.columnNumber}
                      </span>
                    </button>
                    {replace && parts && (
                      <parts.ReplaceMatchAction
                        context={replace}
                        match={match}
                      />
                    )}
                  </div>
                ))
              : null}
          </section>
        );
      })}
    </div>
  );
}
