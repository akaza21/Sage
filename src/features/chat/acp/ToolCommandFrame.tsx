export function ToolCommandFrame({
  label,
  commandLine,
  output,
  descriptionId,
  outcome,
  stepTitle,
}: {
  label: string;
  commandLine: string | null;
  output: string | null;
  descriptionId?: string;
  outcome?: string | null;
  /** Flat AGY command step header + collapsible output instead of a nested Shell card. */
  stepTitle?: string | null;
}) {
  const flat = stepTitle !== undefined;
  const status = outcome ? (
    <p className="acp-tool-command__outcome" role="status" aria-live="off">
      {outcome}
    </p>
  ) : null;
  const outputNode =
    output !== null ? (
      <pre
        id={descriptionId}
        className="acp-tool-command acp-tool-command--output"
        aria-label={label === "Shell" ? "Command output" : "Tool output"}
        tabIndex={0}
      >
        {output || "No output"}
      </pre>
    ) : null;

  return (
    <div className={flat ? "acp-cmd" : "acp-tool-command-frame"}>
      {flat ? (
        <header>
          {!commandLine ? <span>{stepTitle || label}</span> : null}
          {status}
          {commandLine ? (
            <pre
              className="acp-tool-command acp-tool-command--line"
              aria-label="Command line"
              tabIndex={0}
            >
              {commandLine}
            </pre>
          ) : null}
        </header>
      ) : (
        <>
          <p className="acp-tool-command__disclosure" role="note">
            {label}
          </p>
          {commandLine ? (
            <pre
              className="acp-tool-command acp-tool-command--line"
              aria-label="Command line"
              tabIndex={0}
            >
              {commandLine}
            </pre>
          ) : null}
        </>
      )}
      {outputNode ? (
        flat ? (
          <details>
            <summary>Output</summary>
            {outputNode}
          </details>
        ) : (
          outputNode
        )
      ) : null}
      {!flat ? status : null}
    </div>
  );
}
