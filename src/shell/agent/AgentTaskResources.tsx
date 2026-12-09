import type { ComponentProps } from "react";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import { TERMINAL_TURN_STATES } from "../../domain/acp/acpPrimitives";
import { Check } from "../../ui/leanIcons";
import type { AgentResourcesPopover as ResourcesPopover } from "./AgentResourcesPopover";
import { lazyParts } from "../../ui/lazyPartsFactory";
import type * as ResourcesChunk from "./AgentResourcesPopover";

const ResourcesPart = lazyParts<typeof ResourcesChunk>(
  () => import("./AgentResourcesPopover"),
);

const MAX_HEADER_PLAN_STEPS = 100;

export function AgentTaskResources(
  props: ComponentProps<typeof ResourcesPopover>,
) {
  return <ResourcesPart {...props} part="AgentResourcesPopover" />;
}

AgentTaskResources.preload = ResourcesPart.preload;

export function PlanSummaryChip(
  props: ComponentProps<typeof ResourcesChunk.PlanSummaryChip>,
) {
  return <ResourcesPart {...props} part="PlanSummaryChip" />;
}

export function AgentHeaderProgressPill({
  page,
}: {
  page: AcpChatPage | null;
}) {
  if (!page) return null;
  const activeSession = page.currentSessionId ?? page.turns.at(-1)?.sessionId;
  const turns = page.turns.slice(-24);
  let entries: readonly { label: string; state: string }[] | null = null;
  let planTurn: (typeof turns)[number] | undefined;
  let matched = false;
  for (const turn of turns) {
    const inSession = !activeSession || turn.sessionId === activeSession;
    for (const item of turn.items) {
      if (
        item.kind === "plan" &&
        item.payload.entries.length &&
        (inSession || !matched)
      ) {
        entries = item.payload.entries;
        planTurn = turn;
        matched ||= inSession;
      }
    }
  }
  if (!entries || !planTurn) return null;
  const working = turns.some(
    (t) =>
      t.sessionId === planTurn.sessionId && !TERMINAL_TURN_STATES.has(t.state),
  );
  let total = 0,
    done = 0,
    failed = false,
    active = -1,
    next = -1;
  for (const e of entries) {
    if (total >= MAX_HEADER_PLAN_STEPS) break;
    if (!e.label.trim()) continue;
    const s = e.state;
    if (s === "completed" || s === "skipped") done++;
    else {
      if (next < 0) next = total;
      if (s === "inProgress" && active < 0) active = total;
      if (s === "failed") failed = true;
    }
    total++;
  }
  if (!total) return null;
  const allDone = done === total && !failed;
  const turnState = planTurn.state;
  const isFailed = failed || (!working && !allDone && turnState === "failed");
  const isStopped =
    !working && !allDone && !isFailed && turnState !== "completed";
  const progressState = allDone
    ? "done"
    : isFailed
      ? "failed"
      : isStopped
        ? "stopped"
        : "active";
  return (
    <span
      className="agent-task-header__overview-progress"
      data-progress-state={progressState}
      data-progress-live={String(working)}
    >
      {allDone ? (
        <Check size={11} aria-hidden="true" />
      ) : (
        <span className="agent-task-header__progress-dot" aria-hidden="true" />
      )}
      <span>
        {allDone
          ? `${done} / ${total} done`
          : isFailed || isStopped
            ? `${done} / ${total} · ${isFailed ? "Failed" : "Stopped"}`
            : `Step ${(active >= 0 ? active : next) + 1} of ${total}`}
      </span>
    </span>
  );
}
