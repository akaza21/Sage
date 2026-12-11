import { useEffect, type ReactNode } from "react";
import {
  loadChatAccess,
  useChatAccessStore,
} from "../state/sessionAccessActions";
import { useSessionAccessModeStore } from "../../../shared/state/sessionAccessModeStore";
import type { SessionAccessModeCapability } from "../../../domain/sessionAccessMode";
import { chatAccessCandidates, chatAccessEffective } from "./chatAccessMode";
import { CHAT_ACCESS_ICONS } from "./chatAccessIcons";
import type {
  AccessView,
  ComposerAccessControlProps,
} from "../composer/chatComposerRegionProps";
import { ChatAccessDraftSelection } from "./ChatAccessDraftSelection";

interface AccessSelectionProps {
  bindingId: string;
  capabilities: readonly SessionAccessModeCapability[] | undefined;
  error: string | null;
  children: (view: AccessView) => ReactNode;
}

/** A chat's access: its live session's, or the access drafted for it. */
export function ChatAccessView(
  props: AccessSelectionProps &
    Pick<
      ComposerAccessControlProps,
      | "sessionConfig"
      | "chatId"
      | "liveSessionId"
      | "endedPage"
      | "value"
      | "onChange"
    >,
) {
  const { sessionConfig: session, chatId, liveSessionId } = props;
  // A chat with a live session reads that session's access even before ACP
  // `sessionConfig` arrives (e.g. Pi after a Turn 1 auth failure); a chat with
  // no head or switching harness/model drafts for its next session instead.
  const activeSessionId =
    session && !session.removed
      ? session.sageAgentSessionId
      : !session
        ? liveSessionId
        : undefined;
  return activeSessionId && !chatId ? (
    <LiveChatAccess
      {...props}
      sessionId={activeSessionId}
      advertisedModes={
        session?.modes?.availableModes.map((mode) => mode.id) ?? null
      }
    />
  ) : (
    <ChatAccessDraftSelection {...props} />
  );
}

/**
 * A live chat's access: its own mode when it has one the session offers,
 * else its harness default.
 */
function LiveChatAccess({
  bindingId,
  capabilities,
  sessionId,
  advertisedModes,
  error,
  children,
}: AccessSelectionProps & {
  sessionId: string;
  advertisedModes: readonly string[] | null;
}) {
  const stored = useSessionAccessModeStore((state) => state.modes[bindingId]);
  const chat = useChatAccessStore((state) => state.modes[sessionId]);
  const chatError = useChatAccessStore((state) => state.error);
  const unread = chat === undefined;
  useEffect(() => {
    if (unread) void loadChatAccess(sessionId);
  }, [sessionId, unread]);
  const candidates = chatAccessCandidates(capabilities, advertisedModes);
  const effective = chatAccessEffective(stored, candidates, chat);
  return children({
    candidates,
    effective,
    defaultMode: chatAccessEffective(stored, candidates, null),
    error: error ?? chatError,
    sessionId,
    icon: effective ? CHAT_ACCESS_ICONS[effective] : undefined,
    tone:
      effective === "fullAccess" ? " composer__access-label--full" : undefined,
  });
}
