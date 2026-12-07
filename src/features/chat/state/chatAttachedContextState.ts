import type { StoreApi } from "zustand";

import {
  attachedContextKey,
  attachContextToDraft,
  MAX_ATTACHED_CONTEXTS_PER_TURN,
  type AttachedContext,
  parseAttachedContext,
} from "../../../domain/attachedContext";
import {
  boundedChatError,
  type ChatOwnershipIntent,
} from "../../../domain/chatOwnership";
import { errorMessage } from "../../../domain/errors";
import type { WorkbenchState } from "../../../app/storeTypes";
import { emptyChatOwnershipEntry as emptyEntry } from "../../../app/chat/chatOwnershipProjection";

function normalizeEntry(
  entry: WorkbenchState["chatUiById"][string] | undefined,
) {
  return entry
    ? { ...entry, attachedContext: entry.attachedContext ?? [] }
    : emptyEntry();
}

interface Dependencies {
  get: StoreApi<WorkbenchState>["getState"];
  set: StoreApi<WorkbenchState>["setState"];
  ownsChat: (state: WorkbenchState, intent: ChatOwnershipIntent) => boolean;
  activeChatId: (state: WorkbenchState) => string | null;
}

export function createAttachedContextActions({
  get,
  set,
  ownsChat,
  activeChatId,
}: Dependencies) {
  const owned = (intent: ChatOwnershipIntent) => {
    const state = get();
    if (!ownsChat(state, intent)) return null;
    return {
      state,
      entry: normalizeEntry(state.chatUiById[intent.chatId]),
    };
  };
  const write = (
    state: WorkbenchState,
    chatId: string,
    next: ReturnType<typeof normalizeEntry>,
    activeField?: Partial<Pick<WorkbenchState, "chatError" | "composerText">>,
  ) =>
    set({
      chatUiById: { ...state.chatUiById, [chatId]: next },
      ...(activeChatId(state) === chatId ? activeField : undefined),
    });

  return {
    attachChatContext(intent: ChatOwnershipIntent, context: AttachedContext) {
      const current = owned(intent);
      if (!current || current.entry.sending) return false;
      const { state, entry } = current;
      try {
        const attachedContext = attachContextToDraft(
          entry.attachedContext,
          context,
        );
        if (attachedContext === entry.attachedContext) return true;
        write(state, intent.chatId, { ...entry, attachedContext });
        return true;
      } catch (error) {
        const message = boundedChatError(errorMessage(error));
        write(
          state,
          intent.chatId,
          { ...entry, error: message },
          { chatError: message },
        );
        return false;
      }
    },
    detachChatContext(intent: ChatOwnershipIntent, contextKey: string) {
      const current = owned(intent);
      if (!current || current.entry.sending) return false;
      const { state, entry } = current;
      const attachedContext = entry.attachedContext.filter(
        (context) => attachedContextKey(context) !== contextKey,
      );
      if (attachedContext.length === entry.attachedContext.length) return false;
      write(state, intent.chatId, { ...entry, attachedContext });
      return true;
    },
    clearAttachedComposer(
      intent: ChatOwnershipIntent,
      expectedPrompt: string,
      expectedContext: readonly AttachedContext[],
    ) {
      const current = owned(intent);
      if (!current || current.entry.composerText.trim() !== expectedPrompt)
        return false;
      const { state, entry } = current;
      const sentKeys = new Set(expectedContext.map(attachedContextKey));
      const attachedContext = entry.attachedContext.filter(
        (context) => !sentKeys.has(attachedContextKey(context)),
      );
      write(
        state,
        intent.chatId,
        { ...entry, composerText: "", attachedContext },
        { composerText: "" },
      );
      return true;
    },
    restoreAttachedComposer(
      intent: ChatOwnershipIntent,
      composerText: string,
      context: readonly AttachedContext[],
    ) {
      const current = owned(intent);
      if (!current) return false;
      const { state, entry } = current;
      const attachedContext: AttachedContext[] = [];
      const existing = new Set<string>();
      for (const source of [entry.attachedContext, context]) {
        if (!Array.isArray(source)) continue;
        for (const candidate of source.slice(
          0,
          MAX_ATTACHED_CONTEXTS_PER_TURN,
        )) {
          if (attachedContext.length === MAX_ATTACHED_CONTEXTS_PER_TURN) break;
          const parsed = parseAttachedContext(candidate);
          if (!parsed) continue;
          const key = attachedContextKey(parsed);
          if (existing.has(key)) continue;
          existing.add(key);
          attachedContext.push(parsed);
        }
      }
      composerText = entry.composerText || composerText;
      write(
        state,
        intent.chatId,
        { ...entry, composerText, attachedContext },
        { composerText },
      );
      return true;
    },
  };
}
