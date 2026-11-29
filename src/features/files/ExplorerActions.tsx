import { useWorkbenchStore } from "../../app/store";
import { selectOpenProject } from "../../app/workbenchSelectors";
import { childResource } from "../../domain/resourceIdentity";
import { RefreshCw } from "../../ui/leanIcons";
import { ExplorerActionMenu } from "./ExplorerActionMenu";
import { displayRootName, resourceFromKey } from "./explorerRootHelpers";
import { NewFileControl, NewFolderControl } from "./NewFileControl";
import { explorerCreateParent } from "./newFileContract";

function CollapseAllIcon() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="m7 20 5-5 5 5" />
      <path d="m7 4 5 5 5-5" />
    </svg>
  );
}

export function ExplorerActions() {
  const project = useWorkbenchStore(selectOpenProject);
  const projectTransitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const selectedRootId = useWorkbenchStore((state) => state.selectedRootId);
  const selectedResource = useWorkbenchStore((state) => state.selectedResource);
  const tabs = useWorkbenchStore((state) => state.tabs);
  const activeTabId = useWorkbenchStore((state) => state.activeTabId);
  const listings = useWorkbenchStore((state) => state.directoryListings);
  const expanded = useWorkbenchStore((state) => state.expandedDirectories);
  const loadDirectory = useWorkbenchStore((state) => state.loadDirectory);
  const parent = project
    ? explorerCreateParent(
        project,
        selectedRootId,
        selectedResource,
        tabs,
        activeTabId,
        listings,
      )
    : null;
  const rawRootName =
    project?.roots.find((root) => root.id === parent?.rootId)?.name ?? null;
  const parentRootName = rawRootName ? displayRootName(rawRootName) : null;
  const availableRootIds = new Set(
    project?.roots
      .filter((root) => root.availability === "available")
      .map((root) => root.id) ?? [],
  );
  const hasExpanded = Object.entries(expanded).some(([, isOpen]) =>
    Boolean(isOpen),
  );

  const refreshExplorer = () => {
    if (!project || projectTransitioning) return;
    for (const root of project.roots) {
      if (root.availability === "available") {
        void loadDirectory(childResource(root.id), true);
      }
    }
    for (const [key, isOpen] of Object.entries(expanded)) {
      if (!isOpen) continue;
      const resource = resourceFromKey(key);
      if (resource && availableRootIds.has(resource.rootId)) {
        void loadDirectory(resource, true);
      }
    }
  };

  const collapseAllFolders = () => {
    useWorkbenchStore.setState({ expandedDirectories: {} });
  };

  return (
    <div className="sidebar__heading-actions">
      <NewFileControl parent={parent} rootName={parentRootName} />
      <NewFolderControl parent={parent} rootName={parentRootName} />
      <button
        type="button"
        aria-label="Refresh Explorer"
        title="Refresh Explorer"
        disabled={availableRootIds.size === 0 || projectTransitioning}
        onClick={refreshExplorer}
      >
        <RefreshCw size={14} aria-hidden="true" />
      </button>
      <button
        type="button"
        aria-label="Collapse Folders in Explorer"
        title="Collapse Folders in Explorer"
        disabled={!hasExpanded || projectTransitioning}
        onClick={collapseAllFolders}
      >
        <CollapseAllIcon />
      </button>
      <ExplorerActionMenu />
    </div>
  );
}
