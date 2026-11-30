import type { StateCreator } from "zustand";

import type { AttachedContext } from "../domain/attachedContext";
import type { AcpCommandFailure } from "../domain/acp";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import {
  boundedChatError,
  validateChatComposerText,
  type ChatOwnershipEntry,
  type ChatOwnershipIntent,
} from "../domain/chatOwnership";
import { createAttachedContextActions } from "./chatAttachedContextState";
import type { WorkbenchState } from "./store";
import { nextProjectGeneration } from "./projectIntent";
import { emptyChatOwnershipEntry as emptyEntry } from "./chatOwnershipProjection";
import { draftOwnedChatId } from "./newChatDraftSlice";

export interface ChatOwnershipSlice {
  chatOwnershipEpoch: number;
  chatUiById: Record<string, ChatOwnershipEntry>;
  chatError: string | null;
  captureChatOwnership: (
    chatId?: string,
    draft?: object,
  ) => ChatOwnershipIntent | null;
  setChatHarnessSelection: (
    intent: ChatOwnershipIntent,
    selection: { harnessId: string | null; modelId: string | null },
  ) => boolean;
  setChatComposer: (intent: ChatOwnershipIntent, text: string) => boolean;
  attachChatContext: (
    intent: ChatOwnershipIntent,
    context: AttachedContext,
  ) => boolean;
  detachChatContext: (
    intent: ChatOwnershipIntent,
    contextKey: string,
  ) => boolean;
  clearChatComposer: (
    intent: ChatOwnershipIntent,
    expectedPrompt: string,
    expectedContext: readonly AttachedContext[],
  ) => boolean;
  restoreChatComposer: (
    intent: ChatOwnershipIntent,
    prompt: string,
    context: readonly AttachedContext[],
  ) => boolean;
  setChatActionState: (
    intent: ChatOwnershipIntent,
    state: {
      sending: boolean;
      error: string | null;
      errorKind?: AcpCommandFailure["kind"] | null;
      errorUnavailableReason?: ChatOwnershipEntry["errorUnavailableReason"];
      errorBindingId?: string | null;
      errorReceivedAt?: number | null;
      modeError?: string | null;
      modeErrorOwner?: { sessionId: string; runtimeEpoch: string } | null;
      modeChanging?: boolean;
    },
  ) => boolean;
  setComposerText: (text: string) => void;
  sendPrompt: () => Promise<void>;
}

function activeChatId(state: WorkbenchState) {
  return (
    state.tabs.find(
      (tab) => tab.id === state.activeTabId && tab.kind === "chat",
    )?.id ?? null
  );
}

export function ownsChat(state: WorkbenchState, intent: ChatOwnershipIntent) {
  // Chat activation advances projection/native generations, but it must not
  // retire background work owned by the same Project lifetime. The dedicated
  // ownership epoch changes only when that lifetime is authoritatively reset.
  return (
    state.project?.id === intent.projectId &&
    state.chatOwnershipEpoch === intent.ownershipEpoch &&
    (intent.chatId !== draftOwnedChatId(state) ||
      intent.draft === state.newChatDraft?.id) &&
    (state.tabs.some(
      (tab) => tab.id === intent.chatId && tab.kind === "chat",
    ) ||
      state.archivedChats.some((chat) => chat.id === intent.chatId))
  );
}

export const createChatOwnershipSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  ChatOwnershipSlice
> = (set, get) => {
  const contextActions = createAttachedContextActions({
    get,
    set,
    ownsChat,
    activeChatId,
  });
  const updateChatUi = (
    state: WorkbenchState,
    chatId: string,
    next: ChatOwnershipEntry,
    activeExtra?: Partial<WorkbenchState>,
  ) =>
    set({
      chatUiById: { ...state.chatUiById, [chatId]: next },
      ...(activeExtra && activeChatId(state) === chatId ? activeExtra : {}),
    });
  return {
    chatOwnershipEpoch: 0,
    chatUiById: {},
    chatError: null,
    captureChatOwnership: (requestedChatId, draft) => {
      const state = get();
      const chatId = requestedChatId ?? activeChatId(state);
      if (
        !chatId ||
        !state.project ||
        !ownsChat(state, {
          projectId: state.project.id,
          ownershipEpoch: state.chatOwnershipEpoch,
          chatId,
          projectGeneration: state.projectGeneration,
          transitionEpoch: state.nativeTransitionEpoch,
          draft,
        })
      ) {
        return null;
      }
      return {
        projectId: state.project.id,
        ownershipEpoch: state.chatOwnershipEpoch,
        chatId,
        projectGeneration: state.projectGeneration,
        transitionEpoch: state.nativeTransitionEpoch,
        ...(draft ? { draft } : {}),
      };
    },
    setChatHarnessSelection: (intent, selection) => {
      const state = get();
      if (!ownsChat(state, intent)) return false;
      updateChatUi(state, intent.chatId, {
        ...(state.chatUiById[intent.chatId] ?? emptyEntry()),
        ...selection,
      });
      return true;
    },
    setChatComposer: (intent, text) => {
      const state = get();
      if (!ownsChat(state, intent)) return false;
      const entry = state.chatUiById[intent.chatId] ?? emptyEntry();
      try {
        const composerText = validateChatComposerText(text);
        updateChatUi(
          state,
          intent.chatId,
          { ...entry, composerText },
          {
            composerText,
          },
        );
        return true;
      } catch (error) {
        const message = boundedChatError(errorMessage(error));
        updateChatUi(
          state,
          intent.chatId,
          { ...entry, error: message },
          {
            chatError: message,
          },
        );
        return false;
      }
    },
    attachChatContext: contextActions.attachChatContext,
    detachChatContext: contextActions.detachChatContext,
    clearChatComposer: contextActions.clearAttachedComposer,
    restoreChatComposer: (intent, prompt, context) => {
      try {
        return contextActions.restoreAttachedComposer(
          intent,
          validateChatComposerText(prompt),
          context,
        );
      } catch {
        return false;
      }
    },
    setChatActionState: (intent, actionState) => {
      const state = get();
      if (!ownsChat(state, intent)) return false;
      const entry = state.chatUiById[intent.chatId] ?? emptyEntry();
      const updated = {
        ...entry,
        sending: actionState.sending,
        error:
          actionState.error === null
            ? null
            : boundedChatError(actionState.error),
        ...(actionState.errorKind === undefined
          ? {}
          : {
              errorKind: actionState.errorKind,
              errorUnavailableReason:
                actionState.errorUnavailableReason ?? null,
              errorBindingId: actionState.errorBindingId ?? null,
              errorReceivedAt: actionState.errorReceivedAt ?? null,
            }),
        modeError:
          actionState.modeError === undefined
            ? entry.modeError
            : actionState.modeError === null
              ? null
              : boundedChatError(actionState.modeError),
        modeErrorOwner:
          actionState.modeErrorOwner === undefined
            ? entry.modeErrorOwner
            : actionState.modeErrorOwner,
        modeChanging: actionState.modeChanging ?? entry.modeChanging ?? false,
      };
      updateChatUi(state, intent.chatId, updated, {
        sending: updated.sending,
        chatError: updated.error,
      });
      return true;
    },
    setComposerText: (text) => {
      const state = get();
      const chatId = activeChatId(state);
      if (!chatId) return;
      const prev = state.chatUiById[chatId] ?? emptyEntry();
      try {
        const composerText = validateChatComposerText(text);
        updateChatUi(
          state,
          chatId,
          { ...prev, composerText },
          { composerText },
        );
      } catch (error) {
        const message = boundedChatError(errorMessage(error));
        updateChatUi(
          state,
          chatId,
          { ...prev, composerText: state.composerText, error: message },
          { chatError: message },
        );
      }
    },
    sendPrompt: async () => {
      const state = get();
      const chatId = activeChatId(state);
      const text = state.composerText.trim();
      const chatSelection = chatId ? state.chatUiById[chatId] : null;
      const selectedHarnessId = chatId
        ? (chatSelection?.harnessId ?? state.selectedHarnessId)
        : null;
      const selectedModelId = chatId
        ? chatSelection?.harnessId
          ? (chatSelection.modelId ?? null)
          : state.selectedModelId
        : null;
      if (
        !text ||
        !chatId ||
        !state.project ||
        !selectedHarnessId ||
        state.sending ||
        state.projectTransitioning
      ) {
        return;
      }
      const currentEntry = {
        ...(state.chatUiById[chatId] ?? emptyEntry()),
        composerText: state.composerText,
        sending: state.sending,
        error: state.chatError,
      };
      const requestGeneration = nextProjectGeneration(
        currentEntry.requestGeneration,
      );
      const owner: ChatOwnershipIntent = {
        projectId: state.project.id,
        ownershipEpoch: state.chatOwnershipEpoch,
        chatId,
        projectGeneration: state.projectGeneration,
        transitionEpoch: state.nativeTransitionEpoch,
      };
      const pendingEntry: ChatOwnershipEntry = {
        ...currentEntry,
        composerText: "",
        sending: true,
        error: null,
        requestGeneration,
      };
      set({
        chatUiById: { ...state.chatUiById, [chatId]: pendingEntry },
        composerText: "",
        sending: true,
        chatError: null,
        sendRequestGeneration: requestGeneration,
      });
      const finishPrompt = (
        update: (owned: ChatOwnershipEntry) => ChatOwnershipEntry,
        activeExtra?: Partial<WorkbenchState>,
      ) => {
        const current = get();
        const owned = current.chatUiById[chatId];
        if (
          !ownsChat(current, owner) ||
          owned?.requestGeneration !== requestGeneration
        ) {
          return;
        }
        const next = update(owned);
        const active = activeChatId(current) === chatId;
        set({
          chatUiById: { ...current.chatUiById, [chatId]: next },
          ...(active
            ? {
                ...activeExtra,
                composerText: next.composerText,
                sending: false,
                chatError: next.error,
              }
            : activeChatId(current) === null
              ? { sending: false, chatError: null }
              : {}),
        });
      };
      try {
        const result = await getWorkbenchPorts().agent.sendPrompt({
          chatId,
          harnessId: selectedHarnessId,
          modelId: selectedModelId,
          text,
        });
        finishPrompt((owned) => ({ ...owned, sending: false }), {
          sessionId: result.sessionId,
          messages: result.messages,
        });
      } catch (error) {
        finishPrompt((owned) => ({
          ...owned,
          composerText: owned.composerText || text,
          sending: false,
          error: boundedChatError(errorMessage(error)),
        }));
      }
    },
  };
};
import { errorMessage } from "../domain/errors";
