import { LoaderCircle } from "../../../../ui/leanIcons";
import { createContext, type ReactNode } from "react";
import type { AcpItem } from "../../../../domain/acp";
import { Check } from "../../../../ui/leanIcons";
import { WorkbenchPlanSummaryChip } from "../../../../shared/state/workbenchSlots";

type PlanItem = Extract<AcpItem, { kind: "plan" }>;

/** The live reasoning line; one shared element for every place it shows. */
export const liveThinking = (
  <p className="acp-thought acp-live-shimmer" data-activity-kind="thought">
    Thinking
  </p>
);

/** Compact clickable Progress summary chip opening Overview. */
export function PlanActivity({ item }: { item: PlanItem }) {
  return item.payload.entries.length > 0 ? (
    <WorkbenchPlanSummaryChip item={item} />
  ) : null;
}

/** A settled Turn folds its latest plan into this chip beside Worked for. */
export function PlanChip({ item }: { item: PlanItem }) {
  const { entries } = item.payload;
  const done = entries.filter(
    (e) => e.state === "completed" || e.state === "skipped",
  ).length;
  return (
    <span
      className="acp-plan-chip"
      data-activity-kind="plan"
      title="View progress in Overview"
      onClick={() =>
        window.dispatchEvent(
          new CustomEvent("sage:open-overview", { detail: item.chatId }),
        )
      }
    >
      <Check size={14} aria-hidden="true" />
      {`${done}/${entries.length} steps`}
    </span>
  );
}

// The runtime never commits a terminal Turn while a permission is pending (the
// pump tears the session down instead).
export const WorkedTurnTerminal = createContext(false);

export function ToolRunningIndicator() {
  return (
    <span
      className="acp-tool-running"
      role="status"
      aria-label="Running"
      aria-live="off"
    >
      <LoaderCircle size={12} aria-hidden="true" />
    </span>
  );
}

/** One row of the Worked groups; the groups animate and space these. */
export function WorkRow({
  afterMessage = false,
  children,
}: {
  afterMessage?: boolean;
  children: ReactNode;
}) {
  return (
    <div
      className={`chat-transcript-work__row${afterMessage ? " chat-transcript-work__row--after-message" : ""}`}
    >
      {children}
    </div>
  );
}
