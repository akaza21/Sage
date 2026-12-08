import { useEffect, useMemo } from "react";

import { markChatRead } from "../../features/chat";
import { useFinishedVisibleChatMarks } from "../state/agentSelectors";
import {
  isSideChatId,
  useSideChatState,
} from "../../shared/state/sideChatState";

export function ViewedChatReadMark({
  chatIds,
  visible,
}: {
  chatIds: readonly string[];
  visible: boolean;
}) {
  // Both selectors return strings, so unrelated tab or side-chat changes
  // never re-render this.
  const busy = useSideChatState((state) =>
    chatIds
      .filter((chatId) =>
        state.sides.some(
          (side) => side.parentChatId === chatId && side.running,
        ),
      )
      .join("\n"),
  );
  const eligibleChatIds = useMemo(() => {
    const busyIds = busy ? busy.split("\n") : [];
    return chatIds.filter((chatId) => {
      if (isSideChatId(chatId)) return false;
      return !busyIds.includes(chatId);
    });
  }, [busy, chatIds]);
  const seen = useFinishedVisibleChatMarks(eligibleChatIds, visible);
  useEffect(() => {
    if (!seen) return;
    for (const entry of seen.split("\t")) {
      const [chatId, finishedAt] = entry.split("\n");
      if (chatId) {
        markChatRead(chatId, Number(finishedAt));
      }
    }
  }, [seen]);
  return null;
}
