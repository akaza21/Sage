import { useCallback, useRef, useState } from "react";
import { AcpDesktopError } from "../../../../services/acpDesktop";
import {
  controlAcpSession,
  type SessionControlIntent,
} from "../../../../services/acpSessionSurface";
import { currentContext } from "../projection/useAcpChatActions";

export type SessionControlStatus =
  | { kind: "idle" }
  | { kind: "pending" }
  | { kind: "done"; message: string }
  | { kind: "failed"; message: string };

/** `control` addressed to the chat's session (running, or cold `onResume` conversation rewind). */
export function sessionRequest<
  Control extends { kind: string; files?: boolean },
>(chatId: string | null | undefined, control: Control) {
  const context = currentContext(chatId);
  const session = context?.page.sessions.find(
    (item) => item.id === context.page.currentSessionId,
  );
  if (!context || !session) return null;
  if (session.runtimeEpoch) {
    return {
      ...context.scope,
      projectGeneration: context.commandProjectGeneration,
      sessionId: session.id,
      runtimeEpoch: session.runtimeEpoch,
      control,
    };
  }
  const coldRewind =
    control.kind === "rewindConversation" &&
    !control.files &&
    session.capabilities?.rewind?.onResume === true &&
    session.capabilities.rewind.targets !== "latestTurn";
  return coldRewind
    ? {
        ...context.scope,
        projectGeneration: context.commandProjectGeneration,
        sessionId: session.id,
        control,
      }
    : null;
}

export function useSessionControl(boundChatId?: string | null) {
  const [status, setStatus] = useState<SessionControlStatus>({ kind: "idle" });
  const pending = useRef(false);
  const run = useCallback(
    async (control: SessionControlIntent, done: string) => {
      if (pending.current) return false;
      const request = sessionRequest(boundChatId, control);
      if (!request) {
        setStatus({ kind: "failed", message: "The session is not running." });
        return false;
      }
      pending.current = true;
      setStatus({ kind: "pending" });
      try {
        const summary = await controlAcpSession(request);
        setStatus({ kind: "done", message: summary ?? done });
        return true;
      } catch (error) {
        setStatus({
          kind: "failed",
          message:
            error instanceof AcpDesktopError
              ? error.message
              : "The request failed.",
        });
        return false;
      } finally {
        pending.current = false;
      }
    },
    [boundChatId],
  );
  return { status, run };
}
