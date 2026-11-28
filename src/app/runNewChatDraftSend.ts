import type { StoreApi } from "zustand";
import { boundedChatError } from "../domain/chatOwnership";
import { currentProjectLayout } from "./projectProjection";
import { errorMessage } from "../domain/errors";
import { draftChatAccess } from "./chatAccessDrafts";
import type { DraftFileHandoff } from "./chatAccessDraftPort";
import { useChatEffortDraft } from "./chatEffortDraft";
import { effectiveDraftChoice } from "./newChatDraftNavigation";
import type { DraftCreation, NewChatDraft } from "./newChatDraftSlice";
import type { WorkbenchState } from "./store";

export async function runNewChatDraftSend(
  set: StoreApi<WorkbenchState>["setState"],
  get: StoreApi<WorkbenchState>["getState"],
  attempt: NewChatDraft & {
    submission: {
      status: "submitting";
      chatId: string;
      creation: DraftCreation;
    };
  },
  submission: NonNullable<WorkbenchState["pendingFirstSend"]>,
  /** The draft's image handoff, registered with its first image. */
  uploadDraftImages?: (chatId?: string) => Promise<void>,
  /** The draft's file handoff, registered with its staging part. */
  handOffDraftFiles?: DraftFileHandoff,
) {
  let creation = attempt.submission.creation;
  let opening = false;
  // Each step reads the stored draft afresh; only this attempt may use it.
  const current = () => {
    const state = get();
    const draft = state.newChatDraft;
    if (
      (state.project?.id ?? null) !== draft?.projectId ||
      state.chatOwnershipEpoch !== submission.ownershipEpoch ||
      state.projectTransitioning ||
      draft?.submission !== attempt.submission
    )
      throw new Error("Project changed during submission. Retry to continue.");
    return { state, draft };
  };
  try {
    const { state: initial, draft: sent } = current();
    // Creating and opening the chat can reselect the harness, so the choice is
    // fixed against the catalog the user sent from.
    const choice = effectiveDraftChoice(sent, initial);
    if (!choice)
      throw new Error("Choose an available harness and model before sending.");
    if (initial.pendingFirstSend !== submission)
      throw new Error("Chat submission cancelled. Retry to continue.");

    if (creation.status !== "created") {
      const result = await (creation.status === "unconfirmed"
        ? creation.reconcile()
        : initial.createChat(
            attempt.targetProjectId,
            attempt.submission.chatId,
          ));
      // Record the durable result before validating this attempt's ownership.
      // A recovered project can invalidate the attempt, never its creation.
      switch (result.status) {
        case "confirmed":
          creation = { status: "created", chatId: result.chatId };
          break;
        case "unconfirmed":
          creation = {
            status: "unconfirmed",
            chatId: attempt.submission.chatId,
            reconcile: result.reconcile ?? (() => Promise.resolve(result)),
          };
          throw new Error(
            get().error ??
              "Chat creation is unconfirmed. Reload chats before trying again.",
          );
        default:
          creation = { status: "released" };
          throw new Error(
            get().error ?? "Could not create the chat. Try again.",
          );
      }
    }
    if (creation.status === "created") {
      const state = get();
      const createdChatId = creation.chatId;
      const chosen =
        attempt.targetProjectId === undefined
          ? attempt.projectId
          : attempt.targetProjectId;
      // An ACP session needs a project folder; in a project without one (the
      // local project a fresh profile opens) the chat gets a private folder.
      const target =
        choice.bindingId && chosen && folderless(state, chosen) ? null : chosen;
      const actual = state.project?.isInternal ? null : state.project?.id;
      if (target !== actual) {
        current();
        if (get().archivedChats.some((chat) => chat.id === createdChatId)) {
          if (!(await get().restoreChat(createdChatId)))
            throw new Error("Could not reopen the created chat.");
        }
        const source = currentProjectLayout(get());
        if (
          !source?.tabs.some(
            (tab) => tab.id === createdChatId && tab.kind === "chat",
          )
        )
          throw new Error("Created chat is no longer attached.");
        await get().setChatProject(target, {
          ...source,
          activeTabId: createdChatId,
        });
        if ((get().project?.isInternal ? null : get().project?.id) !== target)
          throw new Error(get().error ?? "Could not choose the Chat project.");
      }
    }
    const { state: scoped } = current();
    const accountModels = initial.harnesses.find(
      (harness) => harness.id === choice.harnessId,
    )?.accountModelDiscovery;
    if (accountModels && scoped.project?.id !== initial.project?.id) {
      // Account discovery is scoped to the native cwd. Confirm the chosen
      // model for the newly created workspace before handing off the prompt.
      await scoped.loadHarnessModelsForProjection(
        choice.harnessId,
        choice.modelId,
        scoped.projectGeneration,
        scoped.project!.id,
      );
      const { state: discovered } = current();
      if (
        discovered.harnessDiscoveryPhase !== "ready" ||
        (choice.modelId &&
          !discovered.models.some((model) => model.id === choice.modelId))
      ) {
        throw new Error(
          "Choose an available model for this chat's project before sending.",
        );
      }
    }
    current();
    const { chatId } = creation;
    if (get().pendingFirstSend !== submission)
      throw new Error("Chat submission cancelled. Retry to continue.");
    opening = true;
    if (get().archivedChats.some((chat) => chat.id === chatId)) {
      if (!(await get().restoreChat(chatId)))
        throw new Error(
          "Could not reopen the created chat. Retry to continue.",
        );
    }
    if (get().activeTabId !== chatId)
      await get().activateTab(chatId, submission);
    // All the images move into the created chat's composer, or none, before
    // the prompt does; a first send that is then cancelled keeps them there.
    await uploadDraftImages?.(chatId);
    // The staged files move natively the same way, whole or not at all.
    const staged = await handOffDraftFiles?.(chatId);
    const { state, draft } = current();
    const owner = state.captureChatOwnership(chatId, draft.id);
    // Leaving the chat cancels its send; the handoff then completes unsent.
    if (
      !owner ||
      (state.activeTabId !== chatId && state.pendingFirstSend === submission)
    )
      throw new Error("Could not open the created chat. Retry to continue.");
    // From here through clearing the draft, handoff is synchronous. No project
    // transition can erase the composer between its assignment and release.
    state.setChatHarnessSelection(owner, {
      harnessId: choice.harnessId,
      modelId: choice.modelId,
    });
    if (choice.bindingId && choice.access)
      draftChatAccess(chatId, {
        bindingId: choice.bindingId,
        mode: choice.access,
      });
    if (choice.bindingId && choice.modelId && choice.effort)
      useChatEffortDraft.setState({
        draft: {
          chatId,
          bindingId: choice.bindingId,
          modelId: choice.modelId,
          effort: choice.effort,
        },
      });
    state.setChatComposer(owner, draft.text);
    set({
      newChatDraft: null,
      agentCenter: "chat",
      pendingFirstSend:
        state.pendingFirstSend === submission
          ? {
              ...submission,
              projectId: owner.projectId,
              chatId,
              text: draft.text,
              staged,
            }
          : null,
    });
    return { submission: creation, error: "" };
  } catch (error) {
    // All or nothing: a failed handoff takes the images and files back out of
    // the chat before the draft is shown again and reads its files.
    void uploadDraftImages?.();
    const kept = await handOffDraftFiles?.();
    // Opening the chat moved the center to it; unless the user navigated
    // since, a failed handoff returns to the draft that still holds the prompt.
    if (
      opening &&
      get().pendingFirstSend === submission &&
      get().newChatDraft?.submission === attempt.submission
    )
      set({ agentCenter: "draft" });
    return {
      submission: creation,
      error: boundedChatError(errorMessage(error) + (kept ?? "")),
    };
  }
}

const folderless = (state: WorkbenchState, projectId: string) =>
  projectId === state.project?.id
    ? state.project.roots.length === 0
    : state.projects.find((project) => project.id === projectId)?.rootCount ===
      0;
