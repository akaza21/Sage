import type { StateCreator } from "zustand";
import {
  boundedChatError,
  validateChatComposerText,
  type ChatOwnershipEntry,
  type ChatOwnershipIntent,
} from "../../../domain/chatOwnership";
import { errorMessage } from "../../../domain/errors";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { createAttachedContextActions } from "../../../app/chat/chatAttachedContextState";
import { emptyChatOwnershipEntry as emptyEntry } from "../../../app/chat/chatOwnershipProjection";
import { nextProjectGeneration } from "../../../app/project/projectIntent";
import type { WorkbenchState } from "../../../app/storeTypes";
import { draftOwnedChatId } from "./newChatDraftSlice";
import type { ChatOwnershipSlice } from "./types";

const activeChatId = (s: WorkbenchState) =>
  s.tabs.find((t) => t.id === s.activeTabId && t.kind === "chat")?.id ?? null;

function ownsChat(s: WorkbenchState, intent: ChatOwnershipIntent) {
  return (
    s.project?.id === intent.projectId &&
    s.chatOwnershipEpoch === intent.ownershipEpoch &&
    (intent.chatId !== draftOwnedChatId(s) ||
      intent.draft === s.newChatDraft?.id) &&
    (s.tabs.some((t) => t.id === intent.chatId && t.kind === "chat") ||
      s.archivedChats.some((c) => c.id === intent.chatId))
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
    s: WorkbenchState,
    chatId: string,
    next: ChatOwnershipEntry,
    activeExtra?: Partial<WorkbenchState>,
  ) =>
    set({
      chatUiById: { ...s.chatUiById, [chatId]: next },
      ...(activeExtra && activeChatId(s) === chatId ? activeExtra : {}),
    });

  const applyComposerText = (
    s: WorkbenchState,
    chatId: string,
    text: string,
    preserveActiveOnError: boolean,
  ): boolean => {
    const prev = s.chatUiById[chatId] ?? emptyEntry();
    try {
      const composerText = validateChatComposerText(text);
      updateChatUi(s, chatId, { ...prev, composerText }, { composerText });
      return true;
    } catch (error) {
      const message = boundedChatError(errorMessage(error));
      updateChatUi(
        s,
        chatId,
        {
          ...prev,
          ...(preserveActiveOnError ? { composerText: s.composerText } : {}),
          error: message,
        },
        { chatError: message },
      );
      return false;
    }
  };

  return {
    chatOwnershipEpoch: 0,
    chatUiById: {},
    chatError: null,
    captureChatOwnership: (requestedChatId, draft) => {
      const s = get();
      const chatId = requestedChatId ?? activeChatId(s);
      if (!chatId || !s.project) return null;
      const intent: ChatOwnershipIntent = {
        projectId: s.project.id,
        ownershipEpoch: s.chatOwnershipEpoch,
        chatId,
        projectGeneration: s.projectGeneration,
        transitionEpoch: s.nativeTransitionEpoch,
        ...(draft ? { draft } : {}),
      };
      return ownsChat(s, intent) ? intent : null;
    },
    setChatHarnessSelection: (intent, selection) => {
      const s = get();
      if (!ownsChat(s, intent)) return false;
      updateChatUi(s, intent.chatId, {
        ...(s.chatUiById[intent.chatId] ?? emptyEntry()),
        ...selection,
      });
      return true;
    },
    setChatComposer: (intent, text) => {
      const s = get();
      return ownsChat(s, intent)
        ? applyComposerText(s, intent.chatId, text, false)
        : false;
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
      const s = get();
      if (!ownsChat(s, intent)) return false;
      const entry = s.chatUiById[intent.chatId] ?? emptyEntry();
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
      updateChatUi(s, intent.chatId, updated, {
        sending: updated.sending,
        chatError: updated.error,
      });
      return true;
    },
    setComposerText: (text) => {
      const s = get();
      const chatId = activeChatId(s);
      if (chatId) applyComposerText(s, chatId, text, true);
    },
    sendPrompt: async () => {
      const s = get();
      const chatId = activeChatId(s);
      const text = s.composerText.trim();
      const chatSelection = chatId ? s.chatUiById[chatId] : null;
      const selectedHarnessId = chatId
        ? (chatSelection?.harnessId ?? s.selectedHarnessId)
        : null;
      const selectedModelId = chatId
        ? chatSelection?.harnessId
          ? (chatSelection.modelId ?? null)
          : s.selectedModelId
        : null;
      if (
        !text ||
        !chatId ||
        !s.project ||
        !selectedHarnessId ||
        s.sending ||
        s.projectTransitioning
      )
        return;
      const currentEntry = {
        ...(s.chatUiById[chatId] ?? emptyEntry()),
        composerText: s.composerText,
        sending: s.sending,
        error: s.chatError,
      };
      const requestGeneration = nextProjectGeneration(
        currentEntry.requestGeneration,
      );
      const owner: ChatOwnershipIntent = {
        projectId: s.project.id,
        ownershipEpoch: s.chatOwnershipEpoch,
        chatId,
        projectGeneration: s.projectGeneration,
        transitionEpoch: s.nativeTransitionEpoch,
      };
      set({
        chatUiById: {
          ...s.chatUiById,
          [chatId]: {
            ...currentEntry,
            composerText: "",
            sending: true,
            error: null,
            requestGeneration,
          },
        },
        composerText: "",
        sending: true,
        chatError: null,
        sendRequestGeneration: requestGeneration,
      });
      const finishPrompt = (
        update: (owned: ChatOwnershipEntry) => ChatOwnershipEntry,
        activeExtra?: Partial<WorkbenchState>,
      ) => {
        const cur = get();
        const owned = cur.chatUiById[chatId];
        if (
          !ownsChat(cur, owner) ||
          owned?.requestGeneration !== requestGeneration
        )
          return;
        const next = update(owned);
        const active = activeChatId(cur) === chatId;
        set({
          chatUiById: { ...cur.chatUiById, [chatId]: next },
          ...(active
            ? {
                ...activeExtra,
                composerText: next.composerText,
                sending: false,
                chatError: next.error,
              }
            : activeChatId(cur) === null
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
