import { useChatWorkbench } from "./state/selectors";
import { useMemo } from "react";
import { ChatQueueOwner } from "./ChatQueueOwner";
import { AcpProjectionOwnerContext } from "./acp/acpChatPresentationTypes";
import { useAcpChatProjection } from "./acp/projection/useAcpChatProjection";
import { useAgentChatFocus } from "../../app/chat/agentChatOwner";
import { useAgentSettingsState } from "../../shared/state/agentSettingsState";
import { useDocumentVisible } from "../../ui/useRetainedElement";
import { useWorkbenchTabs } from "../../app/workbenchReads";

// The owner keeps the projection live; it renders nothing from the page.
const noPageRead = () => null;

function ChatProjectionOwner({
  chatId,
  pending,
}: {
  chatId: string;
  pending: boolean;
}) {
  useAcpChatProjection(true, chatId, "read", noPageRead);
  const owned = useMemo(() => new Set([chatId]), [chatId]);
  return (
    <AcpProjectionOwnerContext value={owned}>
      {pending ? <ChatQueueOwner chatId={chatId} /> : null}
    </AcpProjectionOwnerContext>
  );
}

export default function AgentChatRuntime({
  ids,
  visible,
  keepWarm = false,
}: {
  ids: readonly string[];
  visible: boolean;
  keepWarm?: boolean;
}) {
  const tabs = useWorkbenchTabs();
  const chats = useChatWorkbench((state) => state.chatUiById);
  const focus = useAgentChatFocus();
  const diagnostics = useAgentSettingsState(
    (state) => state.page === "Harnesses",
  );
  const awake = useDocumentVisible();
  return ids.map((id) => {
    const chat = chats[id];
    // Only the FIFO head can advance; a blocked head needs explicit retry.
    // A later item may still be sending through Steer.
    const pending = Boolean(
      chat?.queuedPrompts?.[0]?.status === "queued" ||
      chat?.queuedPrompts?.some((prompt) => prompt.status === "sending") ||
      chat?.queuedTurnBarrier,
    );
    return tabs.some((tab) => tab.id === id && tab.kind === "chat") &&
      // Keep the same owner across chat -> Settings, including in-flight reads.
      // Queue and diagnostics demand share its bounded refresh scheduler.
      (visible ||
        (keepWarm && awake) ||
        pending ||
        (diagnostics && awake && focus === id)) ? (
      <ChatProjectionOwner key={id} chatId={id} pending={pending} />
    ) : null;
  });
}
