import { memo, useMemo } from "react";
import { useStore } from "zustand";
import { pinAgentChatOwner } from "../../app/chat/agentChatOwner";
import { acpProjectionStoreFor } from "../../app/acp/acpProjectionRegistry";
import { chatDisplayTitle } from "../../domain/chatTitle";
import { type WorkbenchTab } from "../../domain/workbench";
import {
  projectChatLiveSnapshot,
  type ChatLiveSnapshot,
} from "../../features/chat/acp/projection/chatLiveSnapshot";
import {
  ackChatUnread,
  chatActivityFingerprint,
} from "../../features/chat/acp/projection/chatUnread";
import { renderRegisteredCanvas } from "../surfaceRegistry";

/** Memoized so pane-host state (session chrome, focus memory) does not re-render the transcript. */
export const AgentChatPane = memo(function AgentChatPane({
  tab,
  focused,
  activateTab,
  snapshot: providedSnapshot,
}: {
  tab: WorkbenchTab;
  focused: boolean;
  activateTab: (tabId: string) => Promise<void>;
  snapshot?: ChatLiveSnapshot;
}) {
  const page = useStore(acpProjectionStoreFor(tab.id), (state) =>
    providedSnapshot ? null : state.page,
  );
  const snapshot = useMemo(
    () => providedSnapshot ?? projectChatLiveSnapshot(tab.id, page),
    [providedSnapshot, tab.id, page],
  );
  const title = chatDisplayTitle(tab.title);
  const activityFingerprint = chatActivityFingerprint(snapshot);
  if (focused && activityFingerprint.length > 0) {
    ackChatUnread(tab.id, activityFingerprint);
  }

  function handleFocus() {
    ackChatUnread(tab.id, activityFingerprint);
    if (!focused) {
      pinAgentChatOwner(tab.id, tab.id);
      void activateTab(tab.id);
    }
  }

  return (
    <section
      className={`agent-chat-pane${focused ? " agent-chat-pane--focused" : ""}`}
      aria-label={`Chat pane ${title}`}
      data-chat-id={tab.id}
      tabIndex={-1}
      onPointerDownCapture={handleFocus}
      onFocus={handleFocus}
    >
      {renderRegisteredCanvas("chat", tab)}
    </section>
  );
});
