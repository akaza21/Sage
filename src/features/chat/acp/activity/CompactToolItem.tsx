import { toolStateLabels } from "../turns/statusSemantics";
import { compactToolLabels, toolCommandContent } from "./toolCommandContent";
import { ToolCommandFrame } from "./ToolCommandFrame";
import type { ToolItemProps } from "./ToolItemDetails";
import { ToolItemDetails } from "./ToolItemDetails";

export function CompactToolItem({
  item,
  allowBrowse,
  onOpenResource,
}: ToolItemProps) {
  const presentation = item.payload.presentation;
  const kind = presentation.kind;
  if (kind === "subagent") return null;
  const label = compactToolLabels[kind];
  const execute = kind === "execute";
  const command = label ? toolCommandContent(item) : null;

  return (
    <article
      className="acp-activity acp-tool-compact"
      data-acp-item-id={item.id}
      data-activity-kind={kind}
      data-activity-state={item.toolState}
      role="group"
      aria-label={presentation.label}
    >
      {label && command ? (
        <ToolCommandFrame
          label={label}
          commandLine={
            execute && command.commandLine
              ? `$ ${command.commandLine}`
              : command.commandLine
          }
          output={command.output}
          outputHead={command.outputHead}
          outputTruncated={command.outputTruncated}
          outputOmittedBytes={command.outputOmittedBytes}
          outputOmittedLines={command.outputOmittedLines}
          // A failure reads as a quiet grey fact, as in the Worked-for row.
          outcome={
            execute && presentation.exitCode
              ? `Exited with code ${presentation.exitCode}`
              : item.toolState === "completed"
                ? "✓ Success"
                : toolStateLabels[item.toolState]
          }
          stepTitle={execute ? presentation.label : undefined}
          running={item.toolState === "inProgress"}
        />
      ) : null}
      <ToolItemDetails
        item={item}
        compact
        allowBrowse={allowBrowse}
        onOpenResource={onOpenResource}
      />
    </article>
  );
}
