export function ToolCommandFrame({
  label,
  commandLine,
  output,
  outputHead,
  omittedNote,
  descriptionId,
  outcome,
  stepTitle,
  running = false,
}: {
  label: string;
  commandLine: string | null;
  output: string | null;
  outputHead?: string;
  omittedNote?: string | null;
  descriptionId?: string;
  outcome?: string | null;
  /** Flat AGY command step header + collapsible output instead of a nested Shell card. */
  stepTitle?: string | null;
  running?: boolean;
}) {
  const flat = stepTitle !== undefined;
  const outputLabel = label === "Shell" ? "Command output" : "Tool output";
  const status = outcome ? (
    <p className="acp-tool-command__outcome" role="status" aria-live="off">
      {outcome}
    </p>
  ) : null;
  const pre = (text: string, ariaLabel: string, mod: string, id?: string) => (
    <pre
      id={id}
      className={`acp-tool-command acp-tool-command--${mod}`}
      aria-label={ariaLabel}
      tabIndex={0}
    >
      {text}
    </pre>
  );
  const body =
    output !== null || outputHead ? (
      <>
        {outputHead
          ? pre(
              outputHead,
              `${outputLabel} start`,
              "output acp-tool-command--head",
            )
          : null}
        {omittedNote ? (
          <div
            className="acp-tool-command__omitted"
            role="note"
            data-output-truncated=""
          >
            {omittedNote}
          </div>
        ) : null}
        {output !== null
          ? pre(output || "No output", outputLabel, "output", descriptionId)
          : null}
      </>
    ) : flat && running ? (
      <p className="acp-tool-command__outcome">Running… waiting for output</p>
    ) : null;

  const cmdLine = commandLine ? pre(commandLine, "Command line", "line") : null;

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
