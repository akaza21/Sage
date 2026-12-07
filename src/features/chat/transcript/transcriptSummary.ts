import { useState, type ChangeEvent } from "react";
import type { StagedSummary } from "../composer/pastedTextTypes";
import { useComposerPasteSignal } from "../composer/useComposerPasteSignal";
import type { TurnProjection } from "../../../domain/acp";
import {
  elapsedSecondsBetween,
  formatElapsedSeconds,
} from "../../../domain/modelDisplayName";

export function turnHasActivities(
  turn: TurnProjection,
  workingItemCount: number,
): boolean {
  return (
    workingItemCount > 0 ||
    Boolean(
      turn.sessionActivities?.some(
        (a) => a.kind !== "backgroundTask" && a.kind !== "subagent",
      ),
    ) ||
    (turn.browserOperations?.length ?? 0) > 0 ||
    (turn.browserOperationsCollapsed ?? 0) > 0
  );
}

/** "Worked for 3m 12s" once settled, "Working for 3s" while live. */
export function formatDuration(
  verb: "Worked" | "Working" | "Thought",
  startedAt: number,
  endedAt: number | null,
): string | null {
  const seconds = elapsedSecondsBetween(startedAt, endedAt);
  return seconds === null
    ? null
    : `${verb} for ${formatElapsedSeconds(seconds)}`;
}

export type ComposerPasteWiring = ReturnType<typeof useComposerPaste>;

export function useComposerPaste(
  nativeAcp: boolean,
  activeTurn: boolean,
  disabledReasonId: string,
  onTextChange: (text: string) => void,
) {
  const signal = useComposerPasteSignal();
  const [staged, setStaged] = useState<StagedSummary>();
  // A batch staged before a reload is read back before any send, unfocused too.
  const armed = nativeAcp || signal.seq > 0;
  const noticeId = `${disabledReasonId}-paste`;
  return {
    nativeAcp,
    activeTurn,
    signal,
    setStaged,
    armed,
    noticeId,
    pickFiles: signal.holdPick,
    revision: staged?.revision,
    describedBy: armed && staged ? ` ${noticeId}` : "",
    // Staged pasted text goes with a sent message, never a queued one.
    blocksSend: Boolean(
      staged?.busy ||
      (activeTurn && staged?.revision) ||
      (armed && !staged?.settled),
    ),
    field: {
      onPaste: signal.onPaste,
      onChange(event: ChangeEvent<HTMLTextAreaElement>) {
        const next = event.target.value;
        // Held back with a message, never truncated. A draft is never over
        // the cap, so this never blocks a deletion.
        if (!signal.holdEdit(next)) onTextChange(next);
      },
    },
  };
}
