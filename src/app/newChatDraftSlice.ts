import type { StateCreator } from "zustand";
import type { createNewChatDraftActions } from "./newChatDraftActions";
import type {
  DraftImage,
  NewChatDraft,
  NewChatDraftOpenOptions,
  NewChatDraftSlice,
} from "./storeSliceTypes";
import type { WorkbenchState } from "./storeTypes";

export {
  draftOwnedChatId,
  draftShownFor,
  projectNewChatDraft,
} from "./newChatDraftState";
export type { DraftImage, NewChatDraft, NewChatDraftOpenOptions };

interface DraftOpenIntent {
  projectId?: string | null;
  /** False for automatic continuity, which never retargets unsent work. */
  requestFocus: boolean;
  sourceProjectId: string | null;
  activeTabId: string | null;
  ownershipEpoch: number;
}

export const createNewChatDraftSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  NewChatDraftSlice
> = (set, get) => {
  // Opening the draft loads its actions first. Once visible, edits and the
  // first-send guard stay synchronous, without carrying them on startup.
  let actions: ReturnType<typeof createNewChatDraftActions> | undefined;
  // Coalesce repeated explicit opens into one latest intent while loading.
  let queuedOpen: DraftOpenIntent | null = null;
  const load = async () =>
    (actions ??= (
      await import("./newChatDraftActions")
    ).createNewChatDraftActions(set, get));
  return {
    agentCenter: "chat",
    newChatDraft: null,
    draftFocusRequest: 0,
    newChatDraftOpening: false,
    newChatDraftOpenOutcome: null,
    pendingFirstSend: null,
    openNewChatDraft: async (projectId, options) => {
      const from = get();
      const explicit = options?.requestFocus !== false;
      let request: DraftOpenIntent | null = {
        projectId,
        requestFocus: explicit,
        sourceProjectId: from.project?.id ?? null,
        activeTabId: from.activeTabId,
        ownershipEpoch: from.chatOwnershipEpoch,
      };
      if (explicit)
        set({
          draftFocusRequest:
            (from.draftFocusRequest + 1) % Number.MAX_SAFE_INTEGER,
        });
      if (from.newChatDraftOpening) {
        if (explicit) queuedOpen = request;
        return;
      }
      set({ newChatDraftOpening: true, newChatDraftOpenOutcome: null });
      try {
        do {
          queuedOpen = null;
          let outcome: NewChatDraftSlice["newChatDraftOpenOutcome"] = null;
          try {
            const loaded = await load();
            const now = get();
            if (
              (now.project?.id ?? null) === request.sourceProjectId &&
              now.activeTabId === request.activeTabId &&
              now.chatOwnershipEpoch === request.ownershipEpoch
            )
              await loaded.openNewChatDraft(request.projectId, request);
            else outcome = "cancelled";
          } catch {
            outcome = "failed";
          }
          set({ newChatDraftOpenOutcome: outcome });
          request = queuedOpen;
        } while (request);
      } finally {
        queuedOpen = null;
        set({ newChatDraftOpening: false });
      }
    },
    updateNewChatDraft: (patch) => actions?.updateNewChatDraft(patch),
    selectDraftHarness: async (harnessId) =>
      (await load()).selectDraftHarness(harnessId),
    selectDraftModel: (modelId) => actions?.selectDraftModel(modelId),
    sendNewChatDraft: async () => actions?.sendNewChatDraft(),
    reloadNewChatDraft: async () => actions?.reloadNewChatDraft(),
    discardNewChatDraft: () => actions?.discardNewChatDraft(),
  };
};
