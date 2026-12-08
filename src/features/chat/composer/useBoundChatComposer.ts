import {
  dispatchActivateTab,
  dispatchCaptureChatOwnership,
  dispatchSendPrompt,
  dispatchSetChatComposer,
  readActiveTabId,
} from "../../../app/workbenchReads";
import { useCallback } from "react";
import {
  useBoundAttachedContext,
  useBoundChatError,
  useBoundChatSending,
  useBoundComposerTextValue,
} from "../state/selectors";
import { dispatchSetComposerText } from "../state/chatActionSelectors";
import type { AcpChatPage } from "../../../domain/acp";
import { useChatImageAttachments } from "./useChatImageAttachments";

import { useChatQueueState } from "../useChatQueueState";

export { laterTurnOrder } from "../useChatQueueState";

export function useBoundComposerText(chatId?: string): string {
  return useBoundComposerTextValue(chatId);
}

export function useBoundChatComposerMeta(
  chatId?: string,
  page: AcpChatPage | null = null,
) {
  const queue = useChatQueueState(chatId, page);
  const attachedContext = useBoundAttachedContext(chatId);
  const sending = useBoundChatSending(chatId);
  const chatError = useBoundChatError(chatId);

  const { imagePreviews, imageUploading, addImages, removeAttachedContext } =
    useChatImageAttachments(chatId, attachedContext);

  const setBoundComposerText = useCallback(
    (text: string) => {
      if (chatId) {
        // A bound chat that lost ownership writes nowhere, never into the
        // active chat's field.
        const intent = dispatchCaptureChatOwnership(chatId);
        if (intent) dispatchSetChatComposer(intent, text);
        return;
      }
      dispatchSetComposerText(text);
    },
    [chatId],
  );

  const sendBoundPrompt = useCallback(async () => {
    if (chatId && readActiveTabId() !== chatId) {
      await dispatchActivateTab(chatId);
    }
    await dispatchSendPrompt();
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
