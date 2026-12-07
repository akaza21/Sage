import { draftShownFor } from "../features/chat/state/newChatDraftSlice";
import { useWorkbenchStore } from "../app/store";
import { railChatIdIn, useSideChatState } from "../shared/state/sideChatState";

export function useRailChatId(activeId: string | null) {
  const id = useSideChatState((state) => railChatIdIn(state.sides, activeId));
  return useWorkbenchStore((state) => draftShownFor(state, id)) ? null : id;
}
