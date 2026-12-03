import { useEffect, type ComponentProps } from "react";
import type { AcpChatPage } from "../domain/acpProjection";
import { Check } from "../ui/leanIcons";
import type { AgentResourcesPopover as ResourcesPopover } from "./AgentResourcesPopover";
import { lazyParts } from "../features/chat/lazyParts";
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
  chatId,
  page,
  onOpen,
}: {
  chatId: string;
  page: AcpChatPage | null;
  onOpen: () => void;
}) {
  useEffect(() => {
    const onEvent = (event: Event) => {
      const id = (event as CustomEvent<string>).detail;
      if (!id || id === chatId) onOpen();
    };
    window.addEventListener("sage:open-overview", onEvent);
    return () => window.removeEventListener("sage:open-overview", onEvent);
  }, [chatId, onOpen]);
  if (!page) return null;
  const activeSession = page.currentSessionId ?? page.turns.at(-1)?.sessionId;
  let chosen: readonly { label: string; state: string }[] | null = null;
  let fallback: readonly { label: string; state: string }[] | null = null;
  for (const turn of page.turns.slice(-24)) {
    for (const item of turn.items) {
      if (item.kind !== "plan" || item.payload.entries.length === 0) continue;
      if (!activeSession || turn.sessionId === activeSession)
        chosen = item.payload.entries;
      else fallback = item.payload.entries;
    }
  }
  const entries = (chosen ?? fallback)
    ?.slice(0, MAX_HEADER_PLAN_STEPS)
    .filter((entry) => entry.label.trim().length > 0);
  if (!entries || entries.length === 0) return null;
  let done = 0;
  let failed = false;
  let activeIdx = -1;
  let nextIdx = -1;
  entries.forEach((entry, idx) => {
    if (entry.state === "completed" || entry.state === "skipped") done += 1;
    else {
      if (nextIdx < 0) nextIdx = idx;
      if (entry.state === "inProgress" && activeIdx < 0) activeIdx = idx;
      if (entry.state === "failed") failed = true;
    }
  });
  const total = entries.length;
  const allDone = done === total && !failed;
  const state = allDone ? "done" : failed ? "failed" : "active";
  const stepNum =
    (activeIdx >= 0 ? activeIdx : nextIdx >= 0 ? nextIdx : total - 1) + 1;
  const label = allDone
    ? `${total} / ${total} done`
    : `Step ${stepNum} of ${total}`;
  return (
    <span
      className="agent-task-header__overview-progress"
      data-progress-state={state}
    >
      {allDone ? (
        <Check size={11} aria-hidden="true" />
      ) : (
        <span className="agent-task-header__progress-dot" aria-hidden="true" />
      )}
      <span>{label}</span>
    </span>
  );
}
