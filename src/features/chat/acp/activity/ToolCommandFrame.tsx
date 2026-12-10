function formatByteCount(bytes: number): string {
  if (bytes >= 1_048_576) return `${(bytes / 1_048_576).toFixed(1)} MB`;
  if (bytes >= 1_024) return `${(bytes / 1_024).toFixed(1)} KB`;
  return `${bytes} B`;
}

export function formatOmittedSummary(
  omittedBytes?: number,
  omittedLines?: number,
): string {
  const parts: string[] = [];
  if (omittedBytes && omittedBytes > 0)
    parts.push(formatByteCount(omittedBytes));
  if (omittedLines && omittedLines > 0)
    parts.push(`${omittedLines.toLocaleString("en-US")} lines`);
  return parts.length
    ? `⋯ ${parts.join(" / ")} omitted ⋯`
    : "⋯ Output truncated ⋯";
}

export function ToolCommandFrame({
  label,
  commandLine,
  output,
  outputHead,
  outputTruncated = false,
  outputOmittedBytes,
  outputOmittedLines,
  descriptionId,
  outcome,
  stepTitle,
  running = false,
}: {
  label: string;
  commandLine: string | null;
  output: string | null;
  outputHead?: string;
  outputTruncated?: boolean;
  outputOmittedBytes?: number;
  outputOmittedLines?: number;
  descriptionId?: string;
  outcome?: string | null;
  /** Flat AGY command step header + collapsible output instead of a nested Shell card. */
  stepTitle?: string | null;
  running?: boolean;
}) {
  const flat = stepTitle !== undefined;
  const outputLabel = label === "Shell" ? "Command output" : "Tool output";
  const showOmitted =
    outputTruncated ||
    Boolean(outputHead) ||
    (outputOmittedBytes ?? 0) > 0 ||
    (outputOmittedLines ?? 0) > 0;
  const status = outcome ? (
    <p className="acp-tool-command__outcome" role="status" aria-live="off">
      {outcome}
    </p>
  ) : null;
  const body =
    output !== null || outputHead ? (
      <>
        {outputHead ? (
          <pre
            className="acp-tool-command acp-tool-command--output acp-tool-command--head"
            aria-label={`${outputLabel} start`}
            tabIndex={0}
          >
            {outputHead}
          </pre>
        ) : null}
        {showOmitted ? (
          <div
            className="acp-tool-command__omitted"
            role="note"
            data-output-truncated=""
          >
            {formatOmittedSummary(outputOmittedBytes, outputOmittedLines)}
          </div>
        ) : null}
        {output !== null ? (
          <pre
            id={descriptionId}
            className="acp-tool-command acp-tool-command--output"
            aria-label={outputLabel}
            tabIndex={0}
          >
            {output || "No output"}
          </pre>
        ) : null}
      </>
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
