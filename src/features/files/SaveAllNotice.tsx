import { useEffect } from "react";

import type { SaveAllFailure } from "./state/fileRenameSlice";
import {
  pruneSaveAllReport,
  setSaveAllReport,
  useActiveSaveAllReport,
} from "./state/editorConflictSelectors";
import { resourceKey, sameResource } from "../../domain/resourceIdentity";
import type { WorkbenchTab } from "../../domain/chat";
import type { ProjectRootSummary } from "../../domain/project";
import type { ResourceRef } from "../../domain/resource";
import { Notice } from "../../ui/Notice";
import {
  useOpenProjectRoots,
  useWorkbenchTabs,
} from "../../app/workbenchReads";

/** Files named in the sentence; Details lists each, bounded by open resource tabs. */
const NAMED_FAILURES = 5;

function saveAllPath(
  resource: ResourceRef,
  roots: readonly ProjectRootSummary[],
): string {
  if (roots.length < 2) return resource.relativePath;
  const root = roots.find((candidate) => candidate.id === resource.rootId);
  if (!root) return resource.relativePath;
  const shared = roots.filter((other) => other.name === root.name).length > 1;
  const label = shared ? `${root.name} (root ${root.ordinal + 1})` : root.name;
  return `${label}/${resource.relativePath}`;
}

function unsaved(
  failures: readonly SaveAllFailure[],
  tabs: readonly WorkbenchTab[],
): SaveAllFailure[] {
  return failures.filter(({ resource }) =>
    tabs.some(
      (tab) =>
        tab.kind === "file" &&
        tab.dirty &&
        !!tab.resource &&
        sameResource(tab.resource, resource),
    ),
  );
}

export function SaveAllNotice() {
  const report = useActiveSaveAllReport();
  const roots = useOpenProjectRoots() ?? [];
  const tabs = useWorkbenchTabs();
  const failures = report ? unsaved(report.failures, tabs) : [];
  const stale = !!report && failures.length < report.failures.length;
  // Prune resolved failures from the report so later edits cannot
  // resurrect them.
  useEffect(() => {
    if (!stale) return;
    pruneSaveAllReport(unsaved);
  }, [stale]);
  const count = failures.length;
  if (!report || !count) return null;
  const named = failures
    .slice(0, NAMED_FAILURES)
    .map(({ resource }) => saveAllPath(resource, roots))
    .join(", ");
  const more =
    count > NAMED_FAILURES ? `, and ${count - NAMED_FAILURES} more` : "";
  return (
    <Notice
      identity={`save-all:${report.projectId}`}
      severity="blocking"
      message={`Save All could not save ${count} ${count === 1 ? "file" : "files"}: ${named}${more}.`}
      action={{
        label: "Dismiss",
        onClick: () => setSaveAllReport(null),
      }}
      details={
        <ul>
          {failures.map(({ resource, message }) => (
            <li key={resourceKey(resource)}>
              {saveAllPath(resource, roots)}: {message}
            </li>
          ))}
        </ul>
      }
    />
  );
}
