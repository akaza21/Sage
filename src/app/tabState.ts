import { sameResource } from "../domain/resourceIdentity";
import type { ResourceRef } from "../domain/workbench";
import type { WorkbenchTab } from "../domain/workbench";

export function positionTab(tab: WorkbenchTab, position: number): WorkbenchTab {
  return { ...tab, position };
}

export function orderedTabs(tabs: WorkbenchTab[]): WorkbenchTab[] {
  return [...tabs].sort((left, right) => left.position - right.position);
}

export function closeTab(
  tabs: WorkbenchTab[],
  activeTabId: string,
  closingTabId: string,
): { tabs: WorkbenchTab[]; activeTabId: string | null } {
  const ordered = orderedTabs(tabs);
  const closingIndex = ordered.findIndex((tab) => tab.id === closingTabId);
  const closingTab = ordered[closingIndex];

  if (!closingTab || closingTab.dirty) {
    return { tabs, activeTabId };
  }

  return {
    tabs: ordered.filter((tab) => tab.id !== closingTabId).map(positionTab),
    activeTabId:
      activeTabId === closingTabId
        ? (ordered[closingIndex + 1]?.id ??
          ordered[closingIndex - 1]?.id ??
          null)
        : activeTabId,
  };
}

export const UNSAVED_FILE_REASON =
  "Save or revert this file before renaming or recycling it.";

export function tabsShowing(
  tabs: readonly WorkbenchTab[],
  source: ResourceRef,
): WorkbenchTab[] {
  return tabs.filter(
    (tab) =>
      (tab.kind === "file" || tab.kind === "diff") &&
      sameResource(tab.resource, source),
  );
}

export function fileHasUnsavedChanges(
  state: { tabs: readonly WorkbenchTab[] },
  source: ResourceRef,
): boolean {
  return tabsShowing(state.tabs, source).some((tab) => tab.dirty);
}
