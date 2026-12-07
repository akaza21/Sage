import { Info } from "../../ui/leanIcons";
import type { ChatLiveSnapshot } from "../../features/chat/acp/projection/chatLiveSnapshot";
import { useChatsAwaitingApproval } from "../../features/chat/acp/controls/awaitingApproval";
import type { SessionStatus } from "../../domain/workbench";
import {
  sessionRailPill,
  sessionRailStatusLabel,
} from "../../features/chat/acp/controls/sessionRail";
import { useAgentRailInteractions } from "../navigation/agentRailInteractions";
import { useParentChatStatus } from "../../shared/state/sideChatState";

export function AgentTaskStatus({
  chatId,
  snapshot,
  harnessStatus,
  status,
}: {
  chatId: string;
  snapshot: ChatLiveSnapshot | null;
  harnessStatus?: string;
  status?: SessionStatus;
}) {
  const awaiting = useChatsAwaitingApproval();
  const interactions = useAgentRailInteractions();
  const parentStatus = useParentChatStatus();
  const resolvedStatus = parentStatus(chatId, status);
  const attention = interactions.attention.get(chatId);
  const label =
    sessionRailPill(awaiting.has(chatId), attention) ||
    sessionRailStatusLabel(resolvedStatus, attention) ||
    (resolvedStatus ? "Idle" : (snapshot?.statusLabel ?? "Idle"));
  return (
    <>
      <span
        className="sr-only"
        role="status"
        aria-label={`Chat status: ${label}`}
        title={label}
      >
        {label}
      </span>
      {harnessStatus && !["Idle", "Ready", "Live"].includes(harnessStatus) ? (
        <details className="agent-task-header__harness-status">
          <summary
            aria-label={`Harness status: ${harnessStatus}`}
            title={harnessStatus}
            tabIndex={0}
          >
            <Info
              className="agent-task-header__harness-icon"
              aria-hidden="true"
              size={14}
            />
          </summary>
          <p>{harnessStatus}</p>
        </details>
      ) : null}
    </>
  );
}
