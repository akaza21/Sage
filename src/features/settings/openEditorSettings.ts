import type { SettingsPageId } from "../../domain/settingsNavigation";
import { requestSettingsPage } from "../../shared/state/workbenchSlots";
import { pendingSettingsOpen } from "../../shared/state/workbenchWindowMode";
import type { StoreApi } from "zustand";
import type { WorkbenchState } from "../../app/storeTypes";
import { errorMessage } from "../../domain/errors";
import { editorNavigationUpdate } from "../../shared/state/workbenchSlots";

export default async function openEditorSettings(
  set: StoreApi<WorkbenchState>["setState"],
  get: StoreApi<WorkbenchState>["getState"],
  source: WorkbenchState,
  rememberReturnTab: (tabId: string | null) => void,
  page?: SettingsPageId,
) {
  const id = "settings:appearance";
  const sourceTab = source.tabs.find((tab) => tab.id === source.activeTabId);
  const isCurrent = (current = get()) =>
    current.projectGeneration === source.projectGeneration &&
    current.project?.id === source.project?.id &&
    current.activeTabId === source.activeTabId;
  if (!isCurrent()) {
    pendingSettingsOpen(false);
    return;
  }
  const activating = sourceTab?.id !== id;
  if (activating) {
    try {
      await source.flushActiveEditor();
    } catch (error) {
      pendingSettingsOpen(false);
      if (isCurrent()) set({ error: errorMessage(error) });
      return;
    }
    const current = get();
    if (
      !isCurrent(current) ||
      current.projectTransitioning ||
      current.fileRenameInFlight ||
      current.resourceTrashInFlight
    ) {
      pendingSettingsOpen(false);
      return;
    }
    rememberReturnTab(
      sourceTab?.kind === "file" || sourceTab?.kind === "diff"
        ? sourceTab.id
        : null,
    );
    set({
      tabs: current.tabs.some((tab) => tab.id === id)
        ? current.tabs
        : [
            ...current.tabs,
            {
              id,
              kind: "settings",
              title: "Settings",
              position: current.tabs.length,
              pinned: false,
              dirty: false,
            },
          ],
      activeTabId: id,
      activeEditor: null,
    });
  }
  const navigation = editorNavigationUpdate();
  if (navigation) set(navigation);
  requestSettingsPage(page);
  pendingSettingsOpen(false);
  if (activating)
    void get()
      .persistLayout()
      .catch((error) => set({ error: errorMessage(error) }));
}
