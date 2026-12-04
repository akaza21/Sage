import { create } from "zustand";
import type { SettingsPageId } from "../domain/settingsNavigation";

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
