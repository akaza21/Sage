export function ToolCommandFrame({
  label,
  commandLine,
  output,
  descriptionId,
  outcome,
  stepTitle,
  running = false,
}: {
  label: string;
  commandLine: string | null;
  output: string | null;
  descriptionId?: string;
  outcome?: string | null;
  /** Flat AGY command step header + collapsible output instead of a nested Shell card. */
  stepTitle?: string | null;
  running?: boolean;
}) {
  const flat = stepTitle !== undefined;
  const status = outcome ? (
    <p className="acp-tool-command__outcome" role="status" aria-live="off">
      {outcome}
    </p>
  ) : null;
  const body =
    output !== null ? (
      <pre
        id={descriptionId}
        className="acp-tool-command acp-tool-command--output"
        aria-label={label === "Shell" ? "Command output" : "Tool output"}
        tabIndex={0}
      >
        {output || "No output"}
      </pre>
    ) : flat && running ? (
      <p className="acp-tool-command__outcome">Running… waiting for output</p>
    ) : null;

  const cmdLine = commandLine ? (
    <pre
      className="acp-tool-command acp-tool-command--line"
      aria-label="Command line"
      tabIndex={0}
    >
      {commandLine}
    </pre>
  ) : null;

  return (
    <div className={flat ? "acp-cmd" : "acp-tool-command-frame"}>
      {flat ? (
        <header>
          {!commandLine && <span>{stepTitle || label}</span>}
          {status}
          {cmdLine}
        </header>
      ) : (
        <>
          <p className="acp-tool-command__disclosure" role="note">
            {label}
          </p>
          {cmdLine}
        </>
      )}
      {body &&
        (flat ? (
          <details>
            <summary>Output</summary>
            {body}
          </details>
        ) : (
          body
        ))}
      {!flat && status}
    </div>
  );
}
