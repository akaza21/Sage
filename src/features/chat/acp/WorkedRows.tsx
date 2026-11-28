import { useState } from "react";
import type { AcpItem } from "../../../domain/acp";
import { Check, ChevronRight, XCircle } from "../../../ui/leanIcons";
import { formatDuration } from "../transcriptSummary";

type PlanItem = Extract<AcpItem, { kind: "plan" }>;
type PlanState = PlanItem["payload"]["entries"][number]["state"];

// The protocol reports no skipped state, so none is drawn.
const planStateLabels: Record<PlanState, string> = {
  pending: "Pending",
  inProgress: "In progress",
  completed: "Completed",
  failed: "Failed",
};

function PlanMark({ state }: { state: PlanState }) {
  if (state === "completed")
    return <Check size={14} aria-hidden="true" className="acp-plan__mark" />;
  if (state === "failed")
    return <XCircle size={14} aria-hidden="true" className="acp-plan__mark" />;
  return <span className="acp-plan__dot" aria-hidden="true" />;
}

const completedSteps = (item: PlanItem) =>
  item.payload.entries.filter((entry) => entry.state === "completed").length;

/** The live reasoning line; one shared element for every place it shows. */
export const liveThinking = (
  <p className="acp-thought acp-live-shimmer" data-activity-kind="thought">
    Thinking
  </p>
);

/** The checklist shown while the Turn runs. Its running work shows as the
 * shimmering Worked-for row below it, so the card lists only its steps. */
export function PlanActivity({ item }: { item: PlanItem }) {
  const [expanded, setExpanded] = useState(true);
  const entries = item.payload.entries;
  const complete = completedSteps(item);
  const activityState = entries.some((entry) => entry.state === "failed")
    ? "failed"
    : complete === entries.length
      ? "completed"
      : "inProgress";
  return (
    <section
      className="acp-activity acp-plan"
      aria-label="Agent plan"
      data-activity-kind="plan"
      data-activity-state={activityState}
    >
      <button
        className="acp-plan__summary"
        type="button"
        aria-expanded={expanded}
        onClick={() => setExpanded((current) => !current)}
      >
        <span>Plan</span>
        <span className="acp-state" role="status" aria-live="off">
          {`${complete} of ${entries.length} complete`}
        </span>
      </button>
      {expanded ? (
        <ol>
          {entries.map((entry, index) => (
            <li key={`${index}:${entry.label}`} data-plan-state={entry.state}>
              <PlanMark state={entry.state} />
              <span>{entry.label}</span>
              <span className="sr-only">{planStateLabels[entry.state]}</span>
            </li>
          ))}
        </ol>
      ) : null}
    </section>
  );
}

/** A settled Turn folds its latest plan into this chip beside Worked for. */
export function PlanChip({ item }: { item: PlanItem }) {
  const done = completedSteps(item);
  const total = item.payload.entries.length;
  return (
    <span className="acp-plan-chip" data-activity-kind="plan">
      <Check size={14} aria-hidden="true" />
      {`${done}/${total} steps`}
    </span>
  );
}

/** Latest plan of a settled Turn; it leaves the activity list for the chip. */
export function settledPlan(
  items: readonly AcpItem[],
  terminal: boolean,
): PlanItem | undefined {
  if (!terminal) return undefined;
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index]!;
    if (item.kind === "plan" && item.payload.entries.length > 0) return item;
  }
  return undefined;
}

/** "Thought for Ns", opening to the harness's reasoning summary. */
export function ThoughtRow({
  item,
}: {
  item: Extract<AcpItem, { kind: "thoughtSummary" }>;
}) {
  const [open, setOpen] = useState(false);
  const label =
    formatDuration("Thought", item.createdAt, item.terminalAt) ?? "Thought";
  return (
    <details
      className="acp-activity acp-tool-rollup acp-thought-row"
      data-activity-kind="thought"
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>
        <span className="acp-tool-rollup__summary-copy">
          <span className="acp-tool-rollup__label">{label}</span>
        </span>
        <ChevronRight
          className="acp-tool-rollup__chevron"
          aria-hidden="true"
          size={14}
        />
      </summary>
      {open ? (
        <p className="acp-thought-summary">{item.payload.summary}</p>
      ) : null}
    </details>
  );
}
