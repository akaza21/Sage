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

function SessionWorkingPill({
  count,
  hidden,
}: {
  count: number;
  hidden: boolean;
}) {
  if (count === 0 || hidden) return null;
  return (
    <span
      className="session-working-pill"
      role="status"
      aria-label={`${count} ${count === 1 ? "working turn" : "working turns"}`}
    >
      {count} Working
    </span>
  );
}
