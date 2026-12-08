import {
  dispatchCaptureChatOwnership,
  dispatchSetChatActionState,
  readChatUiById,
} from "../../../app/workbenchReads";
import type { ChatOwnershipEntry } from "../../../domain/chatOwnership";

export function clearChatSignInError(
  boundChatId?: string | null,
  expected?: ChatOwnershipEntry,
) {
  const chatUiById = readChatUiById();
  if (expected && chatUiById[boundChatId ?? ""] !== expected) return;
  const ownership = dispatchCaptureChatOwnership(boundChatId ?? undefined);
  if (!ownership) return;
  dispatchSetChatActionState(ownership, {
    sending: chatUiById[ownership.chatId]?.sending ?? false,
    error: null,
    errorKind: null,
  });
}
