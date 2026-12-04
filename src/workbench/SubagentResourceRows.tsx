import { useEffect, useLayoutEffect, useRef, useState } from "react";

import { openSubagentTab } from "../app/openSubagentTab";
import { useWorkbenchStore } from "../app/store";
import type { AcpChatPage } from "../domain/acpProjection";
import { Check, Circle, CircleX, LoaderCircle } from "../ui/leanIcons";
import { PickerLogo } from "../ui/PickerLogo";
import { focusPopoverDialog } from "../ui/menuPopoverDialogFocus";
import { liveAgent, type RecentAgent } from "./agentArtifactTabPresentation";

export type SubagentTime = { startedAt: number; updatedAt: number };

export const statusText = {
  starting: "Starting",
  working: "Working",
  done: "Done",
  stopped: "Stopped",
  failed: "Failed",
  unknown: "Outcome unavailable",
} as const;

export function useNow(live: boolean): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), live ? 1_000 : 60_000);
    return () => clearInterval(timer);
  }, [live]);
  return now;
}

export function choiceName(page: AcpChatPage, category: string, value: string) {
  for (const option of page.sessionConfig?.configOptions ?? [])
    if (option.type === "select" && (option.category ?? option.id) === category)
      for (const choice of option.options.flatMap((entry) =>
        "options" in entry ? entry.options : [entry],
      ))
        if (choice.value === value) return choice.name;
  return value;
}

/** Bind observations to the latest preceding spawn or native start, not a later reused key. */
export function invocationOf(
  page: AcpChatPage,
  itemId: string,
  agentKey: string,
) {
  let spawn: string | null = null;
  for (const turn of page.turns)
    for (const item of turn.items) {
      if (item.kind === "collaboration") {
        if (
          item.payload.operation === "spawnAgent" &&
          item.payload.agentKeys?.includes(agentKey)
        ) {
          spawn = item.id;
        } else if (
          !spawn &&
          item.payload.agentKey === agentKey &&
          (item.payload.agentKeys?.length ?? 0) === 0 &&
          (item.payload.operation === "started" ||
            item.payload.operation === "completed" ||
            item.payload.operation === "interrupted")
        ) {
          spawn = item.id;
        }
      }
      if (item.id === itemId) return spawn && `${spawn}:${agentKey}`;
    }
  return null;
}

export function subagentTimes(
  page: AcpChatPage,
  agents: readonly RecentAgent[],
): Map<string, SubagentTime> {
  const times = new Map<string, SubagentTime>();
  const byItem = new Map(
    agents.map((agent) => [
      agent.agentKey ? agent.id.slice(0, -agent.agentKey.length - 1) : agent.id,
      agent,
    ]),
  );
  const latest = new Map<string, SubagentTime>();
  for (const turn of page.turns.slice(-128))
    for (const item of turn.items) {
      const agent = byItem.get(item.id);
      if (agent) {
        if (
          item.kind === "collaboration" &&
          agent.agentKey &&
          item.payload.untimedAgents?.includes(agent.agentKey)
        ) {
          latest.delete(agent.agentKey);
          continue;
        }
        const time = { startedAt: item.createdAt, updatedAt: item.updatedAt };
        times.set(agent.id, time);
        if (agent.agentKey) latest.set(agent.agentKey, time);
      } else if (item.kind === "collaboration")
        for (const key of [
          item.payload.agentKey,
          ...(item.payload.agentKeys ?? []),
        ]) {
          const time = key ? latest.get(key) : undefined;
          if (time) time.updatedAt = Math.max(time.updatedAt, item.updatedAt);
        }
    }
  return times;
}

export function subagentAge(updatedAt: number, now: number, active: boolean) {
  const seconds = Math.max(0, Math.floor((now - updatedAt) / 1_000));
  const minutes = Math.floor(seconds / 60);
  const hours = Math.floor(minutes / 60);
  return seconds < 60
    ? active
      ? `${seconds}s`
      : "just now"
    : hours >= 24
      ? `${Math.floor(hours / 24)}d`
      : hours
        ? `${hours}h`
        : `${minutes}m`;
}

function SubagentStatusIcon({ status }: { status: RecentAgent["status"] }) {
  const [Icon, mod] =
    status === "starting" || status === "working"
      ? [LoaderCircle, " agent-subagent-row__spinner"]
      : status === "done"
        ? [Check, " agent-subagent-row__check"]
        : status === "stopped" || status === "failed"
          ? [CircleX, " agent-subagent-row__error"]
          : [Circle, ""];
  return (
    <Icon
      size={13}
      className={`agent-subagent-row__icon${mod}`}
      aria-hidden="true"
    />
  );
}

export function SubagentResourceRows({
  agents,
  page,
  onSelect,
}: {
  agents: readonly RecentAgent[];
  page?: AcpChatPage | null;
  onSelect: () => void;
}) {
  const [showAll, setShowAll] = useState(false);
  const harnesses = useWorkbenchStore((s) => s.harnesses);
  const now = useNow(agents.some((a) => liveAgent(a.status)));
  const times = page ? subagentTimes(page, agents) : null;
  const sessions = page?.sessions ?? [];
  const listRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const dialog = listRef.current?.closest<HTMLElement>('[role="dialog"]');
    if (dialog && dialog === document.activeElement) focusPopoverDialog(dialog);
  }, []);
  return (
    <div ref={listRef} className="agent-task-header__agent-list">
      {(showAll ? agents : agents.slice(0, 4)).map((agent, i) => {
        const { target, status } = agent;
        const time = times?.get(agent.id);
        const age =
          time && liveAgent(status)
            ? ` · ${Math.max(0, Math.floor((now - time.startedAt) / 1_000))}s`
            : null;
        const label =
          agent.label === "Subagent" && agents.length > 1
            ? `Subagent ${i + 1}`
            : agent.label;
        const bid = sessions.find(
          (s) => s.id === target?.owner.sessionId,
        )?.bindingId;
        const harness =
          bid && sessions.some((s) => s.bindingId !== bid)
            ? harnesses.find((h) => h.bindingId === bid)
            : undefined;
        const Row = target ? "button" : "p";
        return (
          <Row
            className="agent-overview__row agent-task-header__agent agent-task-header__resource-row"
            key={agent.id}
            title={harness ? `${label} · ${harness.name}` : label}
            {...(target
              ? {
                  type: "button" as const,
                  "aria-label": `Open subagent ${agent.label === "Subagent" ? `${label}, ${status}` : label}`,
                  onClick: () => {
                    openSubagentTab({ ...target, label });
                    onSelect();
                  },
                }
              : {})}
          >
            <span className="agent-subagent-row__main">
              <SubagentStatusIcon status={status} />
              {harness ? (
                <PickerLogo icon={harness.brand ?? "generic"} />
              ) : null}
              <span className="agent-subagent-row__label">{label}</span>
            </span>
            <span className="agent-subagent-row__status">
              <span>{statusText[status]}</span>
              {age}
            </span>
          </Row>
        );
      })}
      {agents.length > 4 ? (
        <button
          type="button"
          className="acp-ss-see-all"
          onClick={() => setShowAll((v) => !v)}
        >
          {showAll ? "Show less" : "See all"}
        </button>
      ) : null}
    </div>
  );
}
