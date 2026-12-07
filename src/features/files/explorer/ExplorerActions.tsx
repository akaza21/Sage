import {
  useFilesWorkbench,
  useSelectedResource,
  useDirectoryListings,
  useExpandedDirectories,
} from "../state/selectors";
import { selectOpenProject } from "../../../app/workbenchSelectors";
import { childResource } from "../../../domain/resourceIdentity";
import { lucideIcon } from "../../../ui/leanIconCore";
import { RefreshCw } from "../../../ui/leanIcons";
import { ExplorerActionMenu } from "./ExplorerActionMenu";
import {
  displayRootName,
  resourceFromKey,
} from "./explorerActionDialogController";
import { NewFileControl, NewFolderControl } from "./NewFileControl";
import { explorerCreateParent } from "./newFileContract";
import {
  useProjectTransitioning,
  useWorkbenchTabs,
  useActiveTabId,
} from "../../../app/workbenchReads";

const CollapseAllIcon = lucideIcon("chevrons-down-up", [
  "m7 20 5-5 5 5",
  "m7 4 5 5 5-5",
]);

export function ExplorerActions() {
  const project = useFilesWorkbench(selectOpenProject);
  const projectTransitioning = useProjectTransitioning();
  const selectedRootId = useFilesWorkbench((state) => state.selectedRootId);
  const selectedResource = useSelectedResource();
  const tabs = useWorkbenchTabs();
  const activeTabId = useActiveTabId();
  const listings = useDirectoryListings();
  const expanded = useExpandedDirectories();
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
    const loadDirectory = useFilesWorkbench.getState().loadDirectory;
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
    useFilesWorkbench.setState({ expandedDirectories: {} });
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
        <CollapseAllIcon size={14} aria-hidden="true" />
      </button>
      <ExplorerActionMenu />
    </div>
  );
}
