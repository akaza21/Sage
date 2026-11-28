import { SessionWorkingPill } from "./SessionWorkingPill";
export function ChatSessionHeader({
  workingTurnCount,
  projectTransitioning,
  busy,
  canCloseSession,
  canEndSession,
  closeSession,
  endSession,
  harnessStatus,
}: {
  workingTurnCount: number;
  projectTransitioning: boolean;
  busy: boolean;
  canCloseSession: boolean;
  canEndSession: boolean;
  closeSession: () => void;
  endSession: () => void;
  harnessStatus: string;
}) {
  return (
    <header className="surface-header">
      <SessionWorkingPill
        count={workingTurnCount}
        hidden={projectTransitioning}
      />
      <div className="session-controls">
        {canCloseSession ? (
          <button
            className="button button--compact"
            type="button"
            disabled={busy || projectTransitioning}
            onClick={closeSession}
          >
            Close session
          </button>
        ) : null}
        {canEndSession ? (
          <button
            className="button button--compact"
            type="button"
            disabled={busy || projectTransitioning}
            onClick={endSession}
          >
            End session
          </button>
        ) : null}
        <div
          className="session-state"
          aria-label={`Harness status: ${harnessStatus}`}
        >
          {harnessStatus === "Live" ? (
            <span className="session-state__dot" />
          ) : null}
          {harnessStatus}
        </div>
      </div>
    </header>
  );
}
