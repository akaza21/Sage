import {
  newFileResource,
  validateNewFileBasenameContract,
  validateNewFilePath,
} from "../../../domain/filePathContract";
import {
  parentResource,
  resourceKey,
  sameResource,
} from "../../../domain/resourceIdentity";
import type { ResourceState } from "../../../domain/resourceIdentity";
import type { WorkbenchTab } from "../../../domain/chat";
import type { DirectoryListing, ProjectSummary } from "../../../domain/project";
import type { ResourceRef } from "../../../domain/resource";

export const MAX_NEW_FILE_NAME_BYTES = 255;

export { newFileResource, validateNewFilePath };

export function validateNewFileBasename(basename: string): string | null {
  return validateNewFileBasenameContract(basename);
}

export function explorerCreateParent(
  project: ProjectSummary,
  selectedRootId: string | null,
  selectedResource: ResourceRef | null,
  tabs: WorkbenchTab[],
  activeTabId: string | null,
  listings: Record<string, ResourceState<DirectoryListing>>,
): ResourceRef | null {
  const root = project.roots.find(
    (candidate) => candidate.id === selectedRootId,
  );
  if (!root || root.availability !== "available") return null;
  if (!selectedResource || selectedResource.rootId !== root.id) {
    return { rootId: root.id, relativePath: "" };
  }
  if (selectedResource.relativePath === "") return selectedResource;
  const active = tabs.find((tab) => tab.id === activeTabId);
  if (
    (active?.kind === "file" || active?.kind === "diff") &&
    sameResource(active.resource, selectedResource)
  ) {
    return parentResource(selectedResource);
  }
  const listingKey = resourceKey(selectedResource);
  return listings[listingKey]
    ? selectedResource
    : parentResource(selectedResource);
}
