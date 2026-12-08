import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";

import type { AgentSessionChrome } from "../../shared/state/agentChatOwner";
import { useSideChatState } from "../../shared/state/sideChatState";

type Published = Omit<AgentSessionChrome, "chatId" | "actions">;

// A parent whose side chat holds focus keeps publishing its own live chrome, so
// its header cell never mixes its status with another Chat's session.
export function useAgentSessionChromePublisher(
  publish: ((chatId: string, chrome: AgentSessionChrome | null) => void) | null,
  chatId: string | undefined,
  focusedChatId: string | null,
  chrome: Published,
  actions: { closeSession: () => void; endSession: () => void },
  composerRef: RefObject<HTMLTextAreaElement | null>,
) {
  const sessionActions = useRef({
    ...actions,
    focusComposer: () => composerRef.current?.focus(),
  });
  const transcriptRef = useRef({
    acpPage: chrome.acpPage,
    messages: chrome.messages,
  });
  const { closeSession, endSession } = actions;
  const { harnessStatus, canCloseSession, canEndSession, busy } = chrome;
  const { acpPage, messages } = chrome;
  useLayoutEffect(() => {
    transcriptRef.current.acpPage = acpPage;
    transcriptRef.current.messages = messages;
  }, [acpPage, messages]);
  useEffect(() => {
    Object.assign(sessionActions.current, { closeSession, endSession });
  }, [closeSession, endSession]);
  const heldBySide = useSideChatState((state) =>
    state.sides.some(
      (side) => side.parentChatId === chatId && side.id === focusedChatId,
    ),
  );
  const shown = focusedChatId === chatId || heldBySide;
  const hasAcpPage = acpPage !== null;
  const messageCount = messages.length;
  useEffect(() => {
    if (!publish || !chatId || !shown) return;
    publish(chatId, {
      chatId,
      harnessStatus,
      canCloseSession,
      canEndSession,
      busy,
      get acpPage() {
        return transcriptRef.current.acpPage;
      },
      get messages() {
        return transcriptRef.current.messages;
      },
      actions: sessionActions,
    });
  }, [
    publish,
    chatId,
    shown,
    harnessStatus,
    canCloseSession,
    canEndSession,
    busy,
    hasAcpPage,
    messageCount,
  ]);
  useEffect(
    () =>
      publish && chatId && shown ? () => publish(chatId, null) : undefined,
    [publish, chatId, shown],
  );
}
