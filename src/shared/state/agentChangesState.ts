import { create } from "zustand";
import type { FileOperation } from "../../domain/acp/acpProjection";
import type { AgentDiffRef } from "../../domain/agentDiff";
import type { ResourceRef } from "../../domain/resource";

export interface OpenReviewInEditorFile {
  resource: ResourceRef;
  additions: number | null;
  deletions: number | null;
  operation?: FileOperation;
  diffRef?: AgentDiffRef;
  gitScope?: "staged" | "unstaged";
}

export interface OpenReviewInEditorPayload {
  projectId: string;
  chatId: string;
  sessionId: string | null;
  turnId: string | null;
  scope: "thisTurn" | "thisChat" | "allGit";
  files: readonly OpenReviewInEditorFile[];
  turnFiles?: readonly OpenReviewInEditorFile[];
  chatFiles?: readonly OpenReviewInEditorFile[];
  activePath: string | null;
  activeResource: ResourceRef | null;
}

export type ChangesOwner = {
  projectId: string;
  chatId: string;
  sessionId: string | null;
};

type RequestedChangesScope = "thisTurn" | "thisChat" | "unstaged" | "staged";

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
