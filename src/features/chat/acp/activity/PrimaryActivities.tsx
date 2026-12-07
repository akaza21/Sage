import { memo, useMemo, type ReactNode } from "react";
import { WorkRow } from "./WorkedRows";
import { type AcpItem } from "../../../../domain/acp";
import {
  type AgentArtifactOpenHandler,
  type AgentArtifactOwner,
} from "../../../../domain/agentArtifact";
import { CollaborationItem } from "./CollaborationItem";
import { ToolActivityRollup } from "./ToolActivityRollupView";
import { ItemView } from "./TurnActivityItem";
import { withSubagentNames } from "./subagentIdentities";
import { groupPrimaryActivities } from "./toolActivityRollup";
import { liveThinking } from "./WorkedRows";

export interface PrimaryActivitiesProps {
  items: readonly AcpItem[];
  running?: boolean;
  interactive: boolean;
  fileReferenceOwner?: AgentArtifactOwner;
  onOpenResource?: AgentArtifactOpenHandler;
  renderItem?: (item: AcpItem) => ReactNode;
}

function sameItems(
  left: readonly AcpItem[],
  right: readonly AcpItem[],
): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    if (left[i] !== right[i]) return false;
  }
  return true;
}

export const PrimaryActivities = memo(
  function PrimaryActivities({
    items,
    running = false,
    interactive,
    fileReferenceOwner,
    onOpenResource,
    renderItem,
  }: PrimaryActivitiesProps) {
    const grouped = useMemo(
      () => groupPrimaryActivities(withSubagentNames(items)),
      [items],
    );
    const last = grouped.at(-1);
    const isMessage = (activity: (typeof grouped)[number] | undefined) =>
      activity?.kind === "item" &&
      (activity.item.kind === "text" || activity.item.kind === "userPrompt");
    const thinking =
      running &&
      (last?.kind === "collaborationRollup" ||
        (last?.kind === "toolRollup" && last.rollup.kind === "subagent"));
    return (
      <>
        {grouped.map((activity, index) => (
          <WorkRow
            key={
              activity.kind === "toolRollup"
                ? activity.rollup.items[0]?.id
                : activity.kind === "collaborationRollup"
                  ? activity.items[0].id
                  : activity.item.id
            }
            afterMessage={
              activity.kind === "item" &&
              activity.item.kind === "thoughtSummary" &&
              isMessage(grouped[index - 1])
            }
          >
            {activity.kind === "toolRollup" ? (
              <ToolActivityRollup
                rollup={activity.rollup}
                interactive={interactive}
                onOpenResource={onOpenResource}
              />
            ) : activity.kind === "collaborationRollup" ? (
              <CollaborationItem
                item={activity.items[0]}
                items={activity.items}
              />
            ) : renderItem ? (
              renderItem(activity.item)
            ) : (
              <ItemView
                item={activity.item}
                interactive={interactive}
                fileReferenceOwner={fileReferenceOwner}
                onOpenResource={onOpenResource}
              />
            )}
          </WorkRow>
        ))}
        {thinking ? (
          <WorkRow afterMessage={isMessage(last)}>{liveThinking}</WorkRow>
        ) : null}
      </>
    );
  },
  (left, right) =>
    left.running === right.running &&
    left.interactive === right.interactive &&
    left.fileReferenceOwner === right.fileReferenceOwner &&
    left.onOpenResource === right.onOpenResource &&
    left.renderItem === right.renderItem &&
    sameItems(left.items, right.items),
);
