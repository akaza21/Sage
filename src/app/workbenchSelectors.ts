import type { SettingsPageId } from "../domain/settingsNavigation";
import { create } from "zustand";
import type { ProjectSummary } from "../domain/workbench";
import type { WorkbenchState } from "./storeTypes";

export function selectOpenProject(
  state: Pick<WorkbenchState, "project">,
): ProjectSummary | null {
  return state.project;
}

export function selectProjectSwitchBlocked(
  state: Pick<
    WorkbenchState,
    "projectTransitioning" | "sending" | "chatUiById"
  >,
): boolean {
  return (
    state.projectTransitioning ||
    state.sending ||
    Object.values(state.chatUiById).some(
      (chat) => chat.sending || chat.modeChanging,
    )
  );
}

export const COMPACT_WORKBENCH_QUERY = "(max-width: 760px)";

function isCompactWorkbenchViewport() {
  return Boolean(window.matchMedia?.(COMPACT_WORKBENCH_QUERY).matches);
}

export function editorNavigationUpdate() {
  return isCompactWorkbenchViewport() ? { sidebarOpen: false } : undefined;
}

// Only the open intent survives workbench replacement; the mounted dialog owns
// its bounded form state and releases it on dismissal.
export const useProjectCreationState = create(() => ({ open: false }));

export const openProjectCreation = () =>
  useProjectCreationState.setState({ open: true });

export const closeProjectCreation = () =>
  useProjectCreationState.setState({ open: false });

/** Type-only import: the page catalogue stays out of startup. */
export const useSettingsPageRequest = create<{
  page: SettingsPageId | null;
  focusSearch: boolean;
}>(() => ({ page: null, focusSearch: false }));

export function requestSettingsPage(
  page?: SettingsPageId,
  options?: { focusSearch?: boolean },
): void {
  const focus = !!options?.focusSearch;
  if (page || focus)
    useSettingsPageRequest.setState((p) => ({
      page: page ?? p.page,
      focusSearch: focus || p.focusSearch,
    }));
}
