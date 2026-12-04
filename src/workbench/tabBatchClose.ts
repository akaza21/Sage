import type { WorkbenchTab } from "../domain/workbench";

export function closableTabs(
  candidates: readonly WorkbenchTab[],
  allTabs: readonly WorkbenchTab[],
): WorkbenchTab[] {
  let remainingChats = allTabs.filter((item) => item.kind === "chat").length;
  return candidates.filter((candidate) => {
    if (candidate.pinned) return false;
    if (candidate.kind === "chat") {
      if (remainingChats <= 1) return false;
      remainingChats -= 1;
    }
    return true;
  });
}

export function closeBatch(
  candidates: readonly WorkbenchTab[],
  closeTab: (tabId: string) => void,
) {
  let firstDirty: WorkbenchTab | null = null;
  for (const candidate of candidates) {
    if (candidate.dirty) {
      firstDirty ??= candidate;
      continue;
    }
    closeTab(candidate.id);
  }
  if (firstDirty) closeTab(firstDirty.id);
}
