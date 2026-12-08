import { create } from "zustand";

import {
  noteWorkbenchRecentFile as noteRecentFile,
  readWorkbenchRecentFiles as recentFiles,
} from "../../shared/state/workbenchSlots";

export { noteRecentFile, recentFiles };

export const useQuickOpenStore = create<{
  open: boolean;
  seed: string;
  opening: number;
}>(() => ({ open: false, seed: "", opening: 0 }));

const openWith = (seed: string) =>
  useQuickOpenStore.setState((state) => ({
    open: true,
    seed,
    opening: state.opening + 1,
  }));

export const openQuickOpen = () => {
  if (!useQuickOpenStore.getState().open) openWith("");
};
export const openCommandPalette = () => openWith(">");
export const closeQuickOpen = () => useQuickOpenStore.setState({ open: false });
