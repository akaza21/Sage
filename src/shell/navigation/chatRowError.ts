import type { ChatRowError } from "../../features/chat";
import { useChatRowErrorFor } from "../state/railLazySelectors";

export function useChatRowError(
  projectId: string,
  chatId: string,
): ChatRowError | null {
  return useChatRowErrorFor(projectId, chatId);
}

export function chatRowErrorId(projectId: string, chatId: string) {
  return `chat-row-error-${projectId}-${chatId}`;
}
