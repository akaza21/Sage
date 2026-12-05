import { create } from "zustand";

export type ChangesOwner = {
  projectId: string;
  chatId: string;
  sessionId: string | null;
};

export type RequestedChangesScope =
  "thisTurn" | "thisChat" | "unstaged" | "staged";

export type ShowChangesOptions = {
  scope?: RequestedChangesScope;
  focusResourceKey?: string | null;
  turnId?: string | null;
};

export const useAgentChangesState = create<{
  owner: ChangesOwner | null;
  generation: number;
  selected: boolean;
  /** Counts explicit open requests; adopting a session is not one. */
  request: number;
  options?: ShowChangesOptions;
  show: (
    owner: ChangesOwner,
    generation: number,
    options?: ShowChangesOptions,
  ) => void;
  adopt: (owner: ChangesOwner) => void;
  select: (selected: boolean) => void;
  close: () => void;
}>((set) => ({
  owner: null,
  generation: -1,
  selected: false,
  request: 0,
  show: (owner, generation, options) =>
    set((state) => ({
      owner,
      generation,
      selected: true,
      request: state.request + 1,
      options,
    })),
  adopt: (owner) =>
    set((state) =>
      state.owner?.sessionId === null &&
      state.owner.projectId === owner.projectId &&
      state.owner.chatId === owner.chatId
        ? { owner }
        : state,
    ),
  select: (selected) => set({ selected }),
  close: () => set({ owner: null, selected: false, options: undefined }),
}));
