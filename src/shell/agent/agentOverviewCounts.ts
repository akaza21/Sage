import type { AcpChatPage, TurnProjection } from "../../domain/acp";

const LIVE = /^(?:pending|inProgress|waitingForApproval|running)/;

function scanTurns(turns: readonly TurnProjection[]) {
  const latest = new Map<string, string>();
  const status = new Map<string, boolean>();
  for (const turn of turns) {
    const sid = `${turn.sessionId}\0`;
    for (const item of turn.items) {
      if (item.kind === "collaboration") {
        const {
          agentKey: ak,
          operation: op,
          agentKeys,
          agentStates,
        } = item.payload;
        const ks = (agentKeys ?? []).slice(0, 32);
        const st = (agentStates ?? []).slice(0, 32);
        if (op === "spawnAgent") {
          for (const k of ks) {
            const inv = `${item.id}:${k}`;
            latest.set(sid + k, inv);
            const raw = st.find(([a]) => a === k)?.[1];
            if (raw) status.set(inv, LIVE.test(raw));
          }
        } else {
          const inv = ak && op ? latest.get(sid + ak) : undefined;
          if (ak && !ks.length && op && !inv) {
            const id = `${item.id}:${ak}`;
            latest.set(sid + ak, id);
            status.set(id, op === "started");
          } else if (inv && status.get(inv)) status.set(inv, op === "started");
          for (const [k, raw] of st) {
            const hit = latest.get(sid + k);
            if (hit && (!status.has(hit) || status.get(hit)))
              status.set(hit, LIVE.test(raw));
          }
        }
      } else if (
        item.kind === "toolCall" &&
        item.payload.presentation.kind === "subagent" &&
        item.toolState
      )
        status.set(item.id, LIVE.test(item.toolState));
    }
  }
  return [...status.values()].slice(-128);
}

export const countTurnSubagents = (turn: TurnProjection) =>
  scanTurns([turn]).length;

export function recentResourceTurns(page: AcpChatPage): TurnProjection[] {
  let left = 256;
  const turns: TurnProjection[] = [];
  for (const t of page.turns.slice(-128).reverse()) {
    if (!left) break;
    const items = t.items.slice(-left);
    left -= items.length;
    turns.push(items.length === t.items.length ? t : { ...t, items });
  }
  return turns.reverse();
}

const countLivePageAgents = (page: AcpChatPage) =>
  scanTurns(recentResourceTurns(page)).filter(Boolean).length;

export const countBackgroundActivities = (
  page: AcpChatPage | null | undefined,
) =>
  (
    page?.sessionSurface as
      | {
          activities?: { kind?: string; state?: string; stoppable?: boolean }[];
        }
      | undefined
  )?.activities?.filter(
    (a) =>
      a.kind === "backgroundTask" ||
      (a.kind === "subagent" && a.state === "running" && a.stoppable),
  ).length ?? 0;

/**
 * The header's overview badge inputs, all primitives: a header that selects
 * these field by field re-renders only when a count, the plan flag or the
 * current runtime moves, not on every streamed projection delta.
 */
export interface OverviewPageStats {
  currentSessionId: string | null;
  runtimeEpoch: unknown;
  livePageAgents: number;
  fileCount: number;
  hasPlan: boolean;
}

const NO_STATS: OverviewPageStats = {
  currentSessionId: null,
  runtimeEpoch: null,
  livePageAgents: 0,
  fileCount: 0,
  hasPlan: false,
};

export function overviewPageStats(page: AcpChatPage | null): OverviewPageStats {
  if (!page) return NO_STATS;
  const seen = new Set<string>();
  let hasPlan = false;
  for (const turn of page.turns.slice(-24)) {
    for (const item of turn.items) {
      if (item.kind === "plan" && item.payload.entries.length) hasPlan = true;
      if (item.kind !== "fileChangeDiff") continue;
      for (const change of item.payload.changes) {
        if (change.resource.kind === "resource")
          seen.add(change.resource.resource.relativePath);
      }
    }
  }
  const session = page.sessions.find((e) => e.id === page.currentSessionId);
  return {
    currentSessionId: page.currentSessionId,
    runtimeEpoch: session?.runtimeEpoch ?? null,
    livePageAgents: countLivePageAgents(page) + countBackgroundActivities(page),
    fileCount: seen.size,
    hasPlan,
  };
}
