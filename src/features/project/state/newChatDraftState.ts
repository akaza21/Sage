import type { DraftCreation } from "../../../app/storeTypes";
import type { WorkbenchState } from "../../../app/storeTypes";

type DraftOwnerState = Pick<
  WorkbenchState,
  "newChatDraft" | "project" | "tabs" | "archivedChats"
>;

/** Release a draft's creation once its chat is deleted so the next send creates another. */
export function liveDraftCreation(
  creation: DraftCreation,
  state: Pick<WorkbenchState, "tabs" | "archivedChats">,
): DraftCreation {
  return creation.status === "created" &&
    !state.tabs.some((tab) => tab.id === creation.chatId) &&
    !state.archivedChats.some((chat) => chat.id === creation.chatId)
    ? { status: "released" }
    : creation;
}

/** The chat a draft is creating or owns until handoff or discard releases it. */
export function draftOwnedChatId(state: DraftOwnerState) {
  const draft = state.newChatDraft;
  if (!draft || draft.projectId !== state.project?.id) return null;
  const submission =
    draft.submission.status === "submitting"
      ? draft.submission
      : liveDraftCreation(draft.submission, state);
  return submission.status === "released" ? null : submission.chatId;
}

export function draftShownFor(
  state: DraftOwnerState & Pick<WorkbenchState, "agentCenter">,
  shownChatId: string | null,
) {
  return (
    state.agentCenter === "draft" ||
    (shownChatId !== null && shownChatId === draftOwnedChatId(state))
  );
}

export function projectNewChatDraft(
  state: Pick<WorkbenchState, "project" | "newChatDraft" | "pendingFirstSend">,
  projectId: string | null,
  createdChatId?: string | null,
) {
  const draft = state.newChatDraft;
  if (
    draft?.submission.status === "submitting" &&
    draft.submission.chatId === createdChatId
  ) {
    return { newChatDraft: { ...draft, projectId } };
  }
  return (state.project?.id ?? null) === projectId
    ? {}
    : {
        newChatDraft: null,
        agentCenter: "chat" as const,
        pendingFirstSend: null,
      };
}
