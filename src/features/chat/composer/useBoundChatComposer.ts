import { useCallback } from "react";
import { useChatWorkbench } from "../state/selectors";
import type { AcpChatPage } from "../../../domain/acp";
import { useChatImageAttachments } from "./useChatImageAttachments";

import { useChatQueueState } from "../useChatQueueState";

const EMPTY_ATTACHED_CONTEXT = [] as const;
export { laterTurnOrder } from "../useChatQueueState";

export function useBoundComposerText(chatId?: string): string {
  return useChatWorkbench((state) => {
    if (!chatId) return state.composerText;
    return (
      state.chatUiById[chatId]?.composerText ??
      (state.activeTabId === chatId ? state.composerText : "")
    );
  });
}

export function useBoundChatComposerMeta(
  chatId?: string,
  page: AcpChatPage | null = null,
) {
  const queue = useChatQueueState(chatId, page);
  const attachedContext = useChatWorkbench((state) => {
    const ownerId = chatId ?? state.activeTabId;
    return ownerId
      ? (state.chatUiById[ownerId]?.attachedContext ?? EMPTY_ATTACHED_CONTEXT)
      : EMPTY_ATTACHED_CONTEXT;
  });
  const sending = useChatWorkbench((state) =>
    chatId ? (state.chatUiById[chatId]?.sending ?? false) : state.sending,
  );
  const chatError = useChatWorkbench((state) =>
    chatId ? (state.chatUiById[chatId]?.error ?? null) : state.chatError,
  );

  const { imagePreviews, imageUploading, addImages, removeAttachedContext } =
    useChatImageAttachments(chatId, attachedContext);

  const setBoundComposerText = useCallback(
    (text: string) => {
      const state = useChatWorkbench.getState();
      if (chatId) {
        // A bound chat that lost ownership writes nowhere, never into the
        // active chat's field.
        const intent = state.captureChatOwnership(chatId);
        if (intent) state.setChatComposer(intent, text);
        return;
      }
      state.setComposerText(text);
    },
    [chatId],
  );

  const sendBoundPrompt = useCallback(async () => {
    const state = useChatWorkbench.getState();
    if (chatId && state.activeTabId !== chatId) {
      await state.activateTab(chatId);
    }
    await useChatWorkbench.getState().sendPrompt();
  }, [chatId]);

  return {
    ...queue,
    attachedContext,
    imagePreviews,
    imageUploading,
    addImages,
    sending,
    chatError,
    setComposerText: setBoundComposerText,
    removeAttachedContext,
    sendPrompt: sendBoundPrompt,
  };
}

export function useBoundChatComposer(
  chatId?: string,
  page: AcpChatPage | null = null,
) {
  const meta = useBoundChatComposerMeta(chatId, page);
  const composerText = useBoundComposerText(chatId);
  return {
    ...meta,
    composerText,
  };
}
