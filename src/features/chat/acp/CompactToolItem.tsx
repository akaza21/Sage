import { toolStateLabels } from "./statusSemantics";
import { compactToolLabels, toolCommandContent } from "./toolCommandContent";
import { ToolCommandFrame } from "./ToolCommandFrame";
import type { ToolItemProps } from "./ToolItem";
import { ToolItemDetails } from "./ToolItemDetails";

export function CompactToolItem({ item, onOpenResource }: ToolItemProps) {
  const presentation = item.payload.presentation;
  const kind = presentation.kind;
  const label = compactToolLabels[kind];
  if (label === undefined) return null;
  const { commandLine, output } = toolCommandContent(item);
  const execute = kind === "execute";
  // A failure reads as a quiet grey fact, as in the Worked-for row.
  const outcome =
    execute && presentation.exitCode
      ? `Exited with code ${presentation.exitCode}`
      : item.toolState === "completed"
        ? "✓ Success"
        : toolStateLabels[item.toolState];

  return (
    <article
      className="acp-activity acp-tool-compact"
      data-acp-item-id={item.id}
      data-activity-kind={kind}
      data-activity-state={item.toolState}
      role="group"
      aria-label={presentation.label}
    >
      {label ? (
        <ToolCommandFrame
          label={label}
          commandLine={
            execute && commandLine ? `$ ${commandLine}` : commandLine
          }
          output={output}
          outcome={outcome}
          stepTitle={execute ? presentation.label : undefined}
        />
      ) : null}
      <ToolItemDetails
        item={item}
        browse={null}
        onOpenResource={onOpenResource}
      />
    </article>
  );
}
