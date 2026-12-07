import { useState } from "react";
import type { SafeResourceLocation } from "../../../../domain/acp/acpProjection";
import { errorMessage } from "../../../../domain/errors";
import type { BackgroundTerminal } from "../../../../services/acpBackgroundTerminals";
import { rootDisplayName } from "./FileChangeTotals";
import "./background-terminals.css";

function place(
  cwd: SafeResourceLocation | null,
  rootLabels: Readonly<Record<string, string>>,
): string | null {
  if (!cwd) return null;
  if (cwd.kind === "unavailable") return `${cwd.label} · unavailable`;
  const { rootId, relativePath } = cwd.resource;
  return [rootDisplayName(rootLabels, rootId), relativePath]
    .filter(Boolean)
    .join(" / ");
}

export function BackgroundTerminals({
  terminals,
  rootLabels,
  onStop,
  onShowOutput,
}: {
  terminals: readonly BackgroundTerminal[];
  rootLabels: Readonly<Record<string, string>>;
  onStop: (handle: string | null) => Promise<void>;
  /** Opens a terminal's output; absent where the harness offers none. */
  onShowOutput?: (terminal: BackgroundTerminal) => void;
}) {
  const [stopping, setStopping] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const stop = (handle: string | null) => {
    setStopping(true);
    setError(null);
    onStop(handle)
      .catch((cause: unknown) => setError(errorMessage(cause)))
      .finally(() => setStopping(false));
  };
  return (
    <details className="acp-background-terminals">
      <summary>
        <span>Background terminals ({terminals.length})</span>
        <span className="acp-background-terminals__badge">Running</span>
      </summary>
      <ul aria-label="Background terminals">
        {terminals.map((terminal) => {
          const where = place(terminal.cwd, rootLabels);
          return (
            <li
              key={terminal.handle}
              className="acp-background-terminals__card"
            >
              <div className="acp-background-terminals__main">
                <i
                  className="acp-background-terminals__spinner"
                  aria-hidden="true"
                />
                <div className="acp-background-terminals__copy">
                  <code title={terminal.command}>{terminal.command}</code>
                  {where ? (
                    <span className="acp-background-terminals__where">
                      {where}
                    </span>
                  ) : null}
                </div>
              </div>
              <div className="acp-background-terminals__actions">
                {onShowOutput ? (
                  <button
                    className="button button--compact"
                    type="button"
                    aria-label={`Show output of ${terminal.command}`}
                    onClick={() => onShowOutput(terminal)}
                  >
                    Output
                  </button>
                ) : null}
                <button
                  className="button button--compact"
                  type="button"
                  disabled={stopping}
                  aria-label={`Stop ${terminal.command}`}
                  onClick={() => stop(terminal.handle)}
                >
                  Stop
                </button>
              </div>
            </li>
          );
        })}
      </ul>
      <button
        type="button"
        className="button button--compact"
        disabled={stopping}
        onClick={() => stop(null)}
      >
        Stop all
      </button>
      {error ? <p role="alert">{error}</p> : null}
    </details>
  );
}
