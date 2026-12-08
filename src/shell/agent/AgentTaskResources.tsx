import { useEffect, type ComponentProps } from "react";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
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
    const type = "sage:open-overview";
    addEventListener(type, onEvent);
    return () => removeEventListener(type, onEvent);
  }, [chatId, onOpen]);
  if (!page) return null;
  const activeSession = page.currentSessionId ?? page.turns.at(-1)?.sessionId;
  let chosen: readonly { label: string; state: string }[] | null = null;
  let fallback: readonly { label: string; state: string }[] | null = null;
  for (const turn of page.turns.slice(-24)) {
    for (const item of turn.items) {
      if (item.kind !== "plan" || !item.payload.entries.length) continue;
      if (!activeSession || turn.sessionId === activeSession)
        chosen = item.payload.entries;
      else fallback = item.payload.entries;
    }
  }
  const entries = (chosen ?? fallback)
    ?.slice(0, MAX_HEADER_PLAN_STEPS)
    .filter((entry) => entry.label.trim());
  if (!entries?.length) return null;
  let done = 0,
    failed = false,
    active = -1,
    next = -1;
  entries.forEach((e, i) => {
    if (e.state === "completed" || e.state === "skipped") done++;
    else {
      if (next < 0) next = i;
      if (e.state === "inProgress" && active < 0) active = i;
      if (e.state === "failed") failed = true;
    }
  });
  const total = entries.length;
  const allDone = done === total && !failed;
  return (
    <span
      className="agent-task-header__overview-progress"
      data-progress-state={allDone ? "done" : failed ? "failed" : "active"}
    >
      {allDone ? (
        <Check size={11} aria-hidden="true" />
      ) : (
        <span className="agent-task-header__progress-dot" aria-hidden="true" />
      )}
      <span>
        {allDone
          ? `${total} / ${total} done`
          : `Step ${(active >= 0 ? active : next >= 0 ? next : total - 1) + 1} of ${total}`}
      </span>
    </span>
  );
}
