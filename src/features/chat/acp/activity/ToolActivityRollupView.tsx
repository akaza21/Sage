import { memo, useContext, useState } from "react";
import { useUiAppearanceStore } from "../../../../shared/state/uiAppearanceStore";
import { type AgentArtifactOpenHandler } from "../../../../domain/agentArtifact";
import { ChevronRight } from "../../../../ui/leanIcons";
import { ToolItem } from "./ToolItem";
import { WorkedTurnTerminal } from "./WorkedRows";
import { toolStateLabels } from "../turns/statusSemantics";
import {
  liveToolItem,
  liveToolProgress,
  namesCategory,
  toolItemLabel,
  toolRollupDurationLabel,
  toolRollupLabel,
  toolRollupOutcome,
  toolRollupState,
  type ToolRollup,
} from "./toolActivityRollup";

function sameRollup(left: ToolRollup, right: ToolRollup): boolean {
  if (left === right) return false;
  if (
    left.kind !== right.kind ||
    left.commandActivity !== right.commandActivity ||
    left.items.length !== right.items.length
  )
    return false;
  for (let i = 0; i < left.items.length; i += 1) {
    if (left.items[i] !== right.items[i]) return false;
  }
  return true;
}

export const ToolActivityRollup = memo(
  function ToolActivityRollup({
    rollup,
    interactive,
    onOpenResource,
    nested = false,
  }: {
    rollup: ToolRollup;
    interactive: boolean;
    onOpenResource?: AgentArtifactOpenHandler;
    /** A row inside an opened Worked-for row names its own file or command. */
    nested?: boolean;
  }) {
    const verbose = useUiAppearanceStore(
      (s) => s.appearance.conversationSteps === "verbose",
    );
    const [manualExpanded, setManualExpanded] = useState<boolean | null>(null);
    const expanded = manualExpanded ?? (!nested && verbose);
    const turnEnded = useContext(WorkedTurnTerminal);
    const current = liveToolItem(rollup.items, turnEnded);
    const label =
      nested && rollup.items.length === 1
        ? toolItemLabel(rollup.items[0]!, Boolean(current))
        : toolRollupLabel(
            rollup.kind,
            rollup.items,
            rollup.commandActivity,
            turnEnded,
          );
    const state = toolRollupState(rollup.items);
    const live = Boolean(current) || (!turnEnded && state === "inProgress");
    const duration = toolRollupDurationLabel(rollup.items);
    const progress = liveToolProgress(current);
    const outcome = live ? null : toolRollupOutcome(rollup.items);
    return (
      <details
        className="acp-activity acp-tool-rollup"
        data-activity-kind={rollup.kind}
        data-activity-state={state}
        open={expanded}
        onToggle={(event) => {
          const next = event.currentTarget.open;
          if (next !== expanded) setManualExpanded(next);
        }}
      >
        <summary
          aria-label={[
            label,
            progress,
            outcome ?? toolStateLabels[state],
            duration,
          ]
            .filter(Boolean)
            .join(", ")}
        >
          <span className="acp-tool-rollup__summary-copy">
            <span
              className={`acp-tool-rollup__label${live ? " acp-live-shimmer" : ""}`}
            >
              {label}
            </span>
            {outcome ? (
              <span className="acp-tool-rollup__outcome">{`· ${outcome}`}</span>
            ) : null}
            {progress ? (
              <span className="acp-tool-rollup__progress">{progress}</span>
            ) : null}
          </span>
          <ChevronRight
            className="acp-tool-rollup__chevron"
            aria-hidden="true"
            size={14}
          />
        </summary>
        {expanded ? (
          <div className="acp-tool-rollup__items stagger-reveal">
            {rollup.items.map((item) => (
              <div key={item.id} className="acp-tool-rollup__row">
                {rollup.kind !== "subagent" &&
                rollup.kind !== "execute" &&
                (rollup.items.length > 1 ||
                  (!nested && namesCategory(rollup.kind))) ? (
                  <ToolActivityRollup
                    rollup={{
                      kind: item.payload.presentation.kind,
                      commandActivity: "ordinary",
                      items: [item],
                    }}
                    interactive={interactive}
                    onOpenResource={onOpenResource}
                    nested
                  />
                ) : (
                  <ToolItem
                    item={item}
                    compact
                    allowBrowse={interactive}
                    onOpenResource={interactive ? onOpenResource : undefined}
                  />
                )}
              </div>
            ))}
          </div>
        ) : null}
      </details>
    );
  },
  (left, right) =>
    left.interactive === right.interactive &&
    left.onOpenResource === right.onOpenResource &&
    left.nested === right.nested &&
    sameRollup(left.rollup, right.rollup),
);
