import {
  memo,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";

import { useEditorSettingsStore } from "../../../app/editor/editorSettingsStore";
import { openProjectCreation } from "../../../app/workbenchSelectors";
import { useWorkbenchStore } from "../../../app/store";
import { selectOpenProject } from "../../../app/workbenchSelectors";
import {
  childResource,
  resourceKey,
  sameResource,
} from "../../../domain/resourceIdentity";
import type * as MatcherModule from "../../../domain/pathGlobMatcher";
import type { ProjectRootSummary } from "../../../domain/project";
import type { ResourceRef } from "../../../domain/resource";
import type { PopoverPoint } from "../../../ui/pointerPopoverPosition";
import { useRootGitDecorations } from "../../git";
import { ExplorerActions } from "./ExplorerActions";
import {
  ExplorerContextMenuContext,
  createExplorerContextMenu,
  displayRootName,
  isContextMenuKey,
} from "./explorerActionDialogController";
import { ExplorerRow } from "./ExplorerRow";
import { FileKindIcon } from "./FileKindIcon";
import {
  DEFAULT_EXPLORER_VIEWPORT_HEIGHT,
  EXPLORER_ROW_HEIGHT,
  EXPLORER_ROW_LIMIT,
  computeExplorerVirtualWindow,
  flattenFileTree,
  type FlattenedFileTree,
} from "./fileTree";

let matcherModule: typeof MatcherModule | undefined;
// A failed load is reported, and Explorer then shows excluded entries.
const matcherLoaded = import("../../../domain/pathGlobMatcher").then(
  (module) => (matcherModule = module),
  (error: unknown) =>
    console.warn("Explorer could not load the files.exclude matcher", error),
);

const RootTree = memo(function RootTree({
  root,
  tree,
  scrollTop,
  viewportHeight,
  offsetTop,
  scrollContainerRef,
}: {
  root: ProjectRootSummary;
  tree: FlattenedFileTree;
  scrollTop: number;
  viewportHeight: number;
  offsetTop: number;
  scrollContainerRef: RefObject<HTMLDivElement | null>;
}) {
  const selected = useWorkbenchStore((state) => state.selectedResource);
  const listings = useWorkbenchStore((state) => state.directoryListings);
  const expanded = useWorkbenchStore((state) => state.expandedDirectories);
  const loadDirectory = useWorkbenchStore((state) => state.loadDirectory);
  const toggleDirectory = useWorkbenchStore((state) => state.toggleDirectory);
  const selectDirectory = useWorkbenchStore((state) => state.selectDirectory);
  const openFile = useWorkbenchStore((state) => state.openFile);
  const selectRoot = useWorkbenchStore((state) => state.selectRoot);
  const git = useRootGitDecorations(root.id);
  const rootGitDecoration = git?.ui.gitDecorationAt(git.decorations, "", true);
  const selectedRow = useRef<HTMLButtonElement>(null);
  const rootResource = useMemo(() => childResource(root.id), [root.id]);
  const contextMenu = useContext(ExplorerContextMenuContext);
  const openContextMenu = useCallback(
    (resource: ResourceRef, row: HTMLElement, point?: PopoverPoint): void => {
      const state = useWorkbenchStore.getState();
      if (!contextMenu || !state.project || state.projectTransitioning) {
        return;
      }
      if (resource.relativePath === "") state.selectRoot(resource.rootId);
      else state.selectDirectory(resource);
      // Selection is refused while a rename or recycle runs: the menu would
      // then show the actions of what was selected before.
      if (
        !sameResource(useWorkbenchStore.getState().selectedResource, resource)
      ) {
        return;
      }
      contextMenu.open(row, point);
    },
    [contextMenu],
  );
  const rootSelected = sameResource(rootResource, selected);
  const rootName = displayRootName(root.name);
  const rootTitle = rootGitDecoration
    ? `${rootName}, ${rootGitDecoration.label}`
    : rootName;
  const listing = listings[resourceKey(rootResource)];
  const nestedTruncatedResource = tree.entries.find((entry) => {
    const entryListing = listings[resourceKey(entry.resource)];
    return (
      entry.kind === "directory" &&
      expanded[resourceKey(entry.resource)] &&
      entryListing?.phase === "ready" &&
      entryListing.value.truncated
    );
  })?.resource;
  const truncatedResource =
    listing?.phase === "ready" && listing.value.truncated
      ? rootResource
      : (nestedTruncatedResource ?? rootResource);

  const { start, end, paddingTop, paddingBottom } =
    computeExplorerVirtualWindow(
      tree.entries.length,
      scrollTop,
      viewportHeight,
      offsetTop,
    );
  const visibleEntries = tree.entries.slice(start, end);

  useEffect(() => {
    if (!selected || selected.rootId !== root.id || !selected.relativePath) {
      return;
    }
    const index = tree.entries.findIndex((entry) =>
      sameResource(entry.resource, selected),
    );
    if (index < 0) return;
    if (selectedRow.current) {
      selectedRow.current.scrollIntoView?.({ block: "nearest" });
      return;
    }
    const container = scrollContainerRef.current;
    if (!container) return;
    const height =
      container.clientHeight > 0
        ? container.clientHeight
        : DEFAULT_EXPLORER_VIEWPORT_HEIGHT;
    container.scrollTop = Math.max(
      0,
      offsetTop + index * EXPLORER_ROW_HEIGHT - Math.floor(height / 2),
    );
  }, [selected, tree.entries, root.id, offsetTop, scrollContainerRef]);

  return (
    <section className="root-tree">
      <button
        className={`root-tree__heading${
          rootGitDecoration
            ? ` root-tree__heading--git git-tone--${rootGitDecoration.tone}`
            : ""
        }`}
        data-resource-key={resourceKey(rootResource)}
        type="button"
        aria-current={rootSelected ? "page" : undefined}
        aria-label={rootGitDecoration ? rootTitle : undefined}
        title={rootTitle}
        onClick={() => selectRoot(root.id)}
        onContextMenu={(event) => {
          event.preventDefault();
          openContextMenu(rootResource, event.currentTarget, {
            x: event.clientX,
            y: event.clientY,
          });
        }}
        onKeyDown={(event) => {
          if (!isContextMenuKey(event)) return;
          event.preventDefault();
          openContextMenu(rootResource, event.currentTarget);
        }}
      >
        <FileKindIcon path={root.name} entryKind="directory" />
        <span>{rootName}</span>
        <span className={`root-state root-state--${root.availability}`}>
          {root.availability === "available" ? "" : root.availability}
        </span>
        {git && rootGitDecoration ? (
          <git.ui.GitDecorationBadge decoration={rootGitDecoration} />
        ) : null}
      </button>
      {root.availability !== "available" ? (
        <p className="sidebar__empty">{root.message ?? "Root unavailable"}</p>
      ) : null}
      {listing?.phase === "loading" ? (
        <p className="sidebar__empty">Loading files…</p>
      ) : null}
      {listing?.phase === "error" ? (
        <p className="sidebar__empty">{listing.message}</p>
      ) : null}
      <div
        className="root-tree__rows"
        style={
          paddingTop || paddingBottom
            ? { paddingTop, paddingBottom }
            : undefined
        }
      >
        {visibleEntries.map((entry) => {
          const isSelected = sameResource(entry.resource, selected);
          const key = resourceKey(entry.resource);
          return (
            <ExplorerRow
              key={key}
              ref={isSelected ? selectedRow : undefined}
              entry={entry}
              selected={isSelected}
              expanded={Boolean(expanded[key])}
              gitDecoration={git?.ui.gitDecorationAt(
                git.decorations,
                entry.resource.relativePath,
                entry.kind === "directory",
              )}
              GitBadge={git?.ui.GitDecorationBadge}
              onSelectDirectory={selectDirectory}
              onToggleDirectory={toggleDirectory}
              onOpenFile={openFile}
              onContextMenu={openContextMenu}
            />
          );
        })}
      </div>
      {tree.truncated ? (
        <p className="tree__limit">
          Some entries are hidden by the folder safety limit.{" "}
          <button
            type="button"
            onClick={() => void loadDirectory(truncatedResource, true)}
          >
            Refresh folder
          </button>
        </p>
      ) : null}
    </section>
  );
});

export function ExplorerSurface() {
  const project = useWorkbenchStore(selectOpenProject);
  const addProjectRoot = useWorkbenchStore((state) => state.addProjectRoot);
  const listings = useWorkbenchStore((state) => state.directoryListings);
  const expanded = useWorkbenchStore((state) => state.expandedDirectories);
  const hideIgnored = useEditorSettingsStore(
    (store) => store.settings["explorer.showIgnored"] === "hidden",
  );
  const filesExclude = useEditorSettingsStore(
    (store) => store.settings["files.exclude"],
  );
  const [matcher, setMatcher] = useState(matcherModule);
  useEffect(() => {
    if (!matcher) {
      void matcherLoaded.then((module) => module && setMatcher(module));
    }
  }, [matcher]);
  const trees = useMemo(() => {
    let remaining = EXPLORER_ROW_LIMIT;
    let estimatedOffsetTop = 0;
    const excluded = matcher?.pathGlobMatcher(filesExclude);
    return project?.roots.map((root) => {
      const tree = flattenFileTree(
        childResource(root.id),
        listings,
        expanded,
        remaining,
        hideIgnored,
        excluded,
      );
      remaining -= tree.entries.length;
      const offsetTop = estimatedOffsetTop + EXPLORER_ROW_HEIGHT;
      estimatedOffsetTop =
        offsetTop + tree.entries.length * EXPLORER_ROW_HEIGHT;
      return { root, tree, offsetTop };
    });
  }, [project, listings, expanded, hideIgnored, matcher, filesExclude]);
  const treeRef = useRef<HTMLDivElement>(null);
  const [scrollState, setScrollState] = useState({
    scrollTop: 0,
    viewportHeight: 0,
  });
  useEffect(() => {
    const element = treeRef.current;
    if (!element) return;
    const syncHeight = () => {
      const next = element.clientHeight;
      setScrollState((current) =>
        current.viewportHeight === next
          ? current
          : { ...current, viewportHeight: next },
      );
    };
    syncHeight();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(syncHeight);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  const handleScroll = useCallback(() => {
    const element = treeRef.current;
    if (!element) return;
    const snapped =
      Math.floor(element.scrollTop / EXPLORER_ROW_HEIGHT) * EXPLORER_ROW_HEIGHT;
    const height = element.clientHeight;
    setScrollState((current) =>
      current.scrollTop === snapped && current.viewportHeight === height
        ? current
        : { scrollTop: snapped, viewportHeight: height },
    );
  }, []);
  const fileCreateNotice = useWorkbenchStore((state) => state.fileCreateNotice);
  const folderCreateNotice = useWorkbenchStore(
    (state) => state.folderCreateNotice,
  );
  const fileRenameNotice = useWorkbenchStore((state) => state.fileRenameNotice);
  const resourceTrashNotice = useWorkbenchStore(
    (state) => state.resourceTrashNotice,
  );
  const [contextMenu] = useState(createExplorerContextMenu);
  return (
    <ExplorerContextMenuContext.Provider value={contextMenu}>
      <div className="explorer-surface">
        <div className="sidebar__heading">
          <span>Explorer</span>
          <ExplorerActions />
        </div>
        {fileCreateNotice ? (
          <p className="tree__limit" role="status">
            {fileCreateNotice}
          </p>
        ) : null}
        {folderCreateNotice ? (
          <p className="tree__limit" role="status">
            {folderCreateNotice}
          </p>
        ) : null}
        {fileRenameNotice ? (
          <p className="tree__limit" role="status">
            {fileRenameNotice}
          </p>
        ) : null}
        {resourceTrashNotice ? (
          <p className="tree__limit" role="status">
            {resourceTrashNotice}
          </p>
        ) : null}
        <div
          ref={treeRef}
          className="tree"
          role="tree"
          aria-label="Project files"
          onScroll={handleScroll}
        >
          {trees?.length ? (
            trees.map(({ root, tree, offsetTop }) => (
              <RootTree
                key={root.id}
                root={root}
                tree={tree}
                scrollTop={scrollState.scrollTop}
                viewportHeight={scrollState.viewportHeight}
                offsetTop={offsetTop}
                scrollContainerRef={treeRef}
              />
            ))
          ) : (
            <div className="explorer-empty">
              <p className="explorer-empty__title">No Folder Opened</p>
              <p className="explorer-empty__body">
                You have not yet opened a folder.
              </p>
              <button
                className="explorer-empty__action"
                type="button"
                onClick={() => {
                  if (project) void addProjectRoot();
                  else openProjectCreation();
                }}
              >
                Open Folder
              </button>
            </div>
          )}
        </div>
      </div>
    </ExplorerContextMenuContext.Provider>
  );
}

export default ExplorerSurface;
