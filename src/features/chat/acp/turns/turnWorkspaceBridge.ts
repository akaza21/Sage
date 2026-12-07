import { useEffect, useState } from "react";

import { useWorkbenchStore } from "../../../../app/store";
import type { AcpChatPage } from "../../../../domain/acp";
import { terminalTurnStates } from "./statusSemantics";
import type { TurnWorkspaceLedger } from "./turnWorkspaceChanges";

const NONE: TurnWorkspaceLedger = { changes: [], incompleteTurnIds: new Set() };

function sameLedger(
  left: TurnWorkspaceLedger,
  right: TurnWorkspaceLedger,
): boolean {
  if (left === right) return true;
  if (
    left.changes.length !== right.changes.length ||
    left.incompleteTurnIds.size !== right.incompleteTurnIds.size
  ) {
    return false;
  }
  for (const id of left.incompleteTurnIds) {
    if (!right.incompleteTurnIds.has(id)) return false;
  }
  for (let i = 0; i < left.changes.length; i += 1) {
    const a = left.changes[i]!;
    const b = right.changes[i]!;
    if (
      a.turnId !== b.turnId ||
      a.rootId !== b.rootId ||
      a.relativePath !== b.relativePath ||
      a.operation !== b.operation
    ) {
      return false;
    }
  }
  return true;
}

// The loader is imported on demand so it stays out of the initial Agent bundle.
export function useTurnWorkspaceChanges(
  page: AcpChatPage | null,
  enabled: boolean,
  reload = 0,
): TurnWorkspaceLedger {
  const generation = useWorkbenchStore((state) => state.nativeTransitionEpoch);
  const terminalKey = page
    ? page.turns
        .filter(
          (turn) =>
            terminalTurnStates.has(turn.state) &&
            page.sessions.some((session) => session.id === turn.sessionId),
        )
        .map((turn) => `${turn.id}:${turn.state}`)
        .join("\0")
    : "";
  const owner = [page?.projectId, page?.chatId].join("\0");
  const [loaded, setLoaded] = useState({ owner: "", ledger: NONE });
  useEffect(() => {
    if (!enabled || !page || !terminalKey) return;
    const controller = new AbortController();
    void import("./turnWorkspaceChanges")
      .then((module) =>
        module.default(page, String(generation), controller.signal),
      )
      .then((nextLedger) => {
        if (controller.signal.aborted) return;
        const normalized =
          nextLedger.changes.length === 0 &&
          nextLedger.incompleteTurnIds.size === 0
            ? NONE
            : nextLedger;
        setLoaded((prev) =>
          prev.owner === owner && sameLedger(prev.ledger, normalized)
            ? prev
            : { owner, ledger: normalized },
        );
      })
      .catch(() => undefined);
    return () => {
      controller.abort();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- keyed by explicit projectId/chatId/generation/terminalKey/reload tuple
  }, [enabled, page?.projectId, page?.chatId, generation, terminalKey, reload]);
  if (!enabled || !page || !terminalKey) return NONE;
  return loaded.owner === owner ? loaded.ledger : NONE;
}
