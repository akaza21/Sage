import type {
  AcpSessionMutationIntent,
  RuntimeEpoch,
  SageAgentSessionId,
} from "../../../domain/acp";
import { createClientIntentFactory } from "../acp/projection/clientIntent";
import { currentContext } from "../acp/projection/acpActionContext";
import { useState } from "react";
import { acpCommandCatalogDesktop } from "../../../services/acpCommandCatalogDesktop";

export function ComposerCommandRefresh({
  boundChatId,
  owner,
  more,
  omitted,
  onStatusChange,
}: {
  boundChatId?: string;
  owner: string | null;
  more: number;
  omitted: number;
  onStatusChange: (status: string) => void;
}) {
  // Only the IPC call is in flight here; the harness reply arrives later
  // through the catalog change event.
  const [sending, setSending] = useState(false);
  const refresh = async () => {
    if (!owner || sending) return;
    setSending(true);
    try {
      await acpCommandCatalogDesktop.refreshCommands(
        commandCatalogRequest(owner, boundChatId),
      );
    } catch (error) {
      onStatusChange(
        error instanceof Error
          ? error.message
          : "The command list could not be refreshed.",
      );
    } finally {
      setSending(false);
    }
  };
  return (
    <>
      {more > 0 && <span>and {more} more, type to search</span>}
      {more > 0 && omitted > 0 && <br />}
      {omitted > 0 && (
        <span>Catalog truncated: {omitted} commands not shown</span>
      )}
      {owner && (
        <button
          type="button"
          disabled={sending}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => void refresh()}
        >
          Refresh commands
        </button>
      )}
    </>
  );
}

const nextIntentId = createClientIntentFactory();

function commandCatalogRequest(
  owner: string,
  boundChatId?: string,
): AcpSessionMutationIntent {
  const context = currentContext(boundChatId);
  if (!context) throw new Error("This chat is not ready.");
  const [sessionId, runtimeEpoch] = owner.split("\0") as [
    SageAgentSessionId,
    RuntimeEpoch,
  ];
  return {
    ...context.scope,
    projectGeneration: context.commandProjectGeneration,
    expectedProjectionRevision: context.page.projectionRevision,
    clientIntentId: nextIntentId(),
    sessionId,
    runtimeEpoch,
  };
}
