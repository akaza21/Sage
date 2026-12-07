import { useState } from "react";
import type { AcpChatPage, TurnProjection } from "../../../../domain/acp";
import { useAgentSettingsState } from "../../../../shared/state/agentSettingsState";
import { HarnessSignInPart } from "../../lazyParts";
import {
  turnReasonErrorItem,
  turnReasonMessage,
  turnTerminalReasonLabels,
} from "./statusSemantics";
import { Notice } from "../../../../ui/Notice";
import { LazyModuleBoundary } from "../../../../ui/LazyModuleBoundary";

export interface TurnFailureProps {
  turn: TurnProjection;
  onRetry?: () => void;
  page?: AcpChatPage;
  /** An earlier failure is one line; its remediation waits under Details. */
  latest?: boolean;
}

// Disposable WebView state: the newest 64 dismissed turns. A turn id belongs
// to one chat, so this holds each chat's dismissals without a chat key.
const dismissed: string[] = [];

export function RetryTurnButton({ onRetry }: { onRetry: () => void }) {
  return (
    <button className="acp-turn__retry" type="button" onClick={onRetry}>
      Retry
    </button>
  );
}

export function TurnFailure({
  turn,
  onRetry,
  page,
  latest = true,
}: TurnFailureProps) {
  const [hidden, setHidden] = useState(() => dismissed.includes(turn.id));
  if (turn.state !== "failed" || hidden) return null;
  const reason = turn.terminalReason;
  const message =
    turnReasonMessage(turn) ||
    turnTerminalReasonLabels[reason?.kind ?? "other"];
  const error = turnReasonErrorItem(turn);
  const remediation = reason?.remediation?.trim();
  const openHarnesses = () =>
    useAgentSettingsState.getState().open("Harnesses");
  const action = onRetry
    ? { label: "Retry", onClick: onRetry }
    : page
      ? reason?.kind === "authRequired"
        ? { label: "Sign in", onClick: openHarnesses }
        : remediation && /switch models?/i.test(remediation)
          ? {
              label: "Switch model",
              onClick: () =>
                (
                  (document.querySelector('[aria-label="Model"]') as {
                    click(): void;
                  } | null) ?? { click: openHarnesses }
                ).click(),
            }
          : undefined
      : undefined;
  return (
    <div
      className="acp-turn-failure"
      role="group"
      aria-label="Turn failed"
      data-latest={latest}
    >
      <Notice
        identity={turn.id}
        severity="blocking"
        message={
          <>
            <span data-turn-reason-message="">{message}</span>
            {remediation && (
              <span data-turn-reason-remediation=""> {remediation}</span>
            )}
          </>
        }
        announce={false}
        details={
          reason || error ? (
            <LazyModuleBoundary
              label="Failure details"
              load={HarnessSignInPart.preload}
              render={(Details) => (
                <Details turn={turn} page={page} error={error?.payload} />
              )}
            />
          ) : undefined
        }
        action={action}
        // The latest failure holds the turn's only Retry, so it stays.
        onDismiss={
          latest
            ? undefined
            : () => {
                if (dismissed.push(turn.id) > 64) dismissed.shift();
                setHidden(true);
              }
        }
      />
    </div>
  );
}
