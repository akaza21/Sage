import type { TurnSessionActivity } from "../../../../domain/acp";
import { Check, Circle, CircleX, LoaderCircle } from "../../../../ui/leanIcons";
import { WorkRow } from "../activity/WorkedRows";

const stateLabels: Record<TurnSessionActivity["state"], string> = {
  running: "Running",
  completed: "Completed",
  failed: "Failed",
  cancelled: "Cancelled",
};
// A running row has no icon; it shows the spinner.
const stateIcons: Partial<Record<TurnSessionActivity["state"], typeof Check>> =
  { completed: Check, failed: CircleX, cancelled: Circle };

// Session activities carry no order relative to the Turn's items, so they
// follow them. Running rows are not live regions: state is read, not announced.
export function TurnSessionActivities({
  activities,
}: {
  activities?: readonly TurnSessionActivity[];
}) {
  // Background tasks live in Overview / SessionSurfacePanel, and subagents
  // already render in CollaborationItem + Overview without duplicating here.
  const shown = activities?.filter(
    (a) => a.kind !== "backgroundTask" && a.kind !== "subagent",
  );
  if (!shown?.length) return null;
  return (
    <WorkRow>
      <ul className="acp-session-activities">
        {shown.map((activity, index) => {
          if (activity.kind === "compaction") {
            return (
              <li
                key={`${index}:${activity.label}`}
                className="acp-compaction-divider"
                data-activity-kind="compaction"
                data-activity-state={activity.state}
                role="status"
              >
                <span className="acp-compaction-divider__chip">
                  {`${activity.label}${activity.progress ? ` · ${activity.progress}` : ""}`}
                </span>
              </li>
            );
          }
          const running = activity.state === "running";
          const Icon = stateIcons[activity.state];
          return (
            <li
              key={`${index}:${activity.label}`}
              className="acp-activity-row acp-session-activity"
              data-activity-state={activity.state}
            >
              {Icon ? (
                <Icon size={14} aria-hidden="true" />
              ) : (
                <span className="acp-tool-running" aria-hidden="true">
                  <LoaderCircle size={12} aria-hidden="true" />
                </span>
              )}
              <span className={running ? "acp-live-shimmer" : ""}>
                {activity.label}
              </span>
              <span className="sr-only">{`, ${stateLabels[activity.state]}${activity.progress ? ": " : ""}`}</span>
              {activity.progress && (
                <span className="acp-session-activity__detail">
                  {activity.progress}
                </span>
              )}
            </li>
          );
        })}
      </ul>
    </WorkRow>
  );
}
