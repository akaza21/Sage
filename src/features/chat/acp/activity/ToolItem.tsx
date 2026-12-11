import { memo, useId } from "react";
import { CompactToolItem } from "./CompactToolItem";
import { terminalToolStates, toolStateLabels } from "../turns/statusSemantics";
import { liveToolProgress, toolDurationLabel } from "./toolActivityRollup";
import { toolCommandContent } from "./toolCommandContent";
import { ToolCommandFrame } from "./ToolCommandFrame";
import { ToolItemDetails } from "./ToolItemDetails";
import { ToolRunningIndicator } from "./WorkedRows";
import type { OpenResourceTarget, ToolItemProps } from "./ToolItemDetails";

export type { OpenResourceTarget };

export const ToolItem = memo(function ToolItem({
  item,
  compact = false,
  allowBrowse = true,
  onOpenResource,
}: ToolItemProps) {
  const descriptionId = useId();
  const { inputSummary, presentation } = item.payload;
  const kind = presentation.kind;
  if (compact && kind !== "subagent")
    return (
      <CompactToolItem
        item={item}
        allowBrowse={allowBrowse}
        onOpenResource={onOpenResource}
      />
    );
  const {
    commandLine,
    output: outputSummary,
    outputHead,
    omittedNote,
    spillTarget,
  } = toolCommandContent(item);
  const detail =
    kind === "mcp" || kind === "webSearch"
      ? null
      : kind === "execute"
        ? outputSummary
        : (outputSummary ?? inputSummary);
  const visualState = item.toolState;
  const label =
    kind === "mcp"
      ? presentation.serverLabel === "MCP"
        ? presentation.toolLabel
        : `${presentation.serverLabel} · ${presentation.toolLabel}`
      : presentation.label;
  const progress = liveToolProgress(item);
  const status = toolStateLabels[visualState];
  const terminal = terminalToolStates.has(visualState);
  const toolOutput =
    kind === "execute" || kind === "fetch" || detail === null
      ? null
      : outputSummary;
  const inlineOutput = kind !== "fetch" && outputSummary !== null;
  const duration = terminal
    ? toolDurationLabel(item.createdAt, item.terminalAt ?? null)
    : null;
  return (
    <article
      className={`acp-activity${compact ? "" : " acp-activity-card"} acp-tool-card acp-tool-card--${visualState}`}
      role="group"
      aria-label={label}
      aria-describedby={detail ? descriptionId : undefined}
      data-activity-kind={kind}
      data-activity-state={visualState}
      data-acp-item-id={item.id}
    >
      {detail && !inlineOutput ? (
        <span className="sr-only" id={descriptionId}>
          {detail}
        </span>
      ) : null}
      <header className="acp-tool-card__header">
        {/* Worked-for rows carry no kind icon; only a running call marks. */}
        {visualState === "inProgress" ? <ToolRunningIndicator /> : null}
        <strong>{label}</strong>
        {duration ? (
          <span className="acp-tool-card__duration">{duration}</span>
        ) : null}
        {visualState !== "inProgress" ? (
          <span
            className="acp-state"
            role="status"
            aria-label={terminal ? `${label}: ${status}` : status}
            aria-live="off"
            aria-atomic="true"
          >
            {status}
          </span>
        ) : null}
      </header>
      {progress ? <p className="acp-tool-card__progress">{progress}</p> : null}
      {kind === "execute" &&
      (commandLine || outputSummary !== null || outputHead) ? (
        <ToolCommandFrame
          label="Shell"
          commandLine={commandLine ? `$ ${commandLine}` : null}
          output={outputSummary}
          outputHead={outputHead}
          omittedNote={omittedNote}
          spillTarget={spillTarget}
          descriptionId={descriptionId}
        />
      ) : null}
      <ToolItemDetails
        item={item}
        allowBrowse={allowBrowse}
        onOpenResource={onOpenResource}
      />
      {toolOutput !== null ? (
        <details className="acp-tool-command-frame acp-tool-output" open>
          <summary className="acp-tool-command__disclosure">
            Tool output
          </summary>
          {omittedNote ? (
            <div
              className="acp-tool-command__omitted"
              role="note"
              data-output-truncated=""
            >
              <span>{omittedNote}</span>
            </div>
          ) : null}
          <pre
            id={descriptionId}
            className="acp-tool-command acp-tool-command--output"
            aria-label="Tool output"
          >
            {toolOutput}
          </pre>
        </details>
      ) : null}
      {detail && !inlineOutput ? (
        <details className="acp-details">
          <summary>Tool details</summary>
          <p>{detail}</p>
        </details>
      ) : null}
    </article>
  );
});
