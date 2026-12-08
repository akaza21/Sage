import { useWorkbenchStore } from "../../../app/store";

export function useArtifactChatAttachedContext(chatId: string) {
  return useWorkbenchStore(
    (state) => state.chatUiById[chatId]?.attachedContext,
  );
}
