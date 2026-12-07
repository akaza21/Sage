import type { useComposerDictation } from "./composerChrome";
import { ArrowUp, Square } from "../../../ui/leanIcons";
import { DictationMicButton } from "../voice/DictationMicButton";

export function ComposerTurnControl({
  dictation,
  activeTurn,
  hasContent,
  onCancelTurn,
  sendDisabled,
  disabledReason,
  disabledReasonId,
}: {
  dictation: ReturnType<typeof useComposerDictation>;
  activeTurn: boolean;
  hasContent: boolean;
  /** Absent while Cancel is unavailable. */
  onCancelTurn?: (() => void) | null;
  sendDisabled: boolean;
  disabledReason?: string | null;
  disabledReasonId?: string;
}) {
  const reason = (sendDisabled && disabledReason) || undefined;
  return (
    <>
      <DictationMicButton dictation={dictation} />
      {/* Muted until there is something to send; a running turn queues it. */}
      <button
        type="submit"
        className="send-button"
        aria-label="Send message"
        // A disabled reason stays a native title: WebKit sends no pointer
        // events to a disabled button.
        title={reason}
        data-tooltip={activeTurn ? "Queue message" : ""}
        aria-describedby={reason && disabledReasonId}
        data-ready={(hasContent && !sendDisabled) || undefined}
        disabled={sendDisabled || !hasContent}
        // Held Enter that stopped dictation must not repeat onto Send.
        onKeyDown={(event) =>
          event.repeat && event.key === "Enter" && event.preventDefault()
        }
      >
        <ArrowUp aria-hidden="true" />
      </button>
      {/* Stop sits beside Send while a turn runs, so typing still queues.
          When the turn ends, useTerminalTurnFocus returns focus to the
          prompt. */}
      {activeTurn ? (
        <button
          type="button"
          className="send-button send-button--cancel"
          aria-label="Cancel turn"
          data-tooltip="Stop"
          disabled={!onCancelTurn}
          onClick={onCancelTurn ?? undefined}
        >
          <Square aria-hidden="true" />
        </button>
      ) : null}
    </>
  );
}
