import { useEffect, useMemo, useState } from "react";
import { Check, ChevronDown, ChevronRight } from "../../ui/leanIcons";
import { CircleDot } from "../../ui/leanIconNodesLazy";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import type { ChatGoalRecord } from "../../services/overviewPreferences";
import "./overview-extensions.css";

const MAX_COLLAPSED = 4;

export function OverviewGoalsSection({
  chatId,
  page,
}: {
  chatId: string;
  page: AcpChatPage | null;
}) {
  const [collapsed, setCollapsed] = useState(false);
  const [showAll, setShowAll] = useState(false);
  const [storedState, setStoredState] = useState<{
    chatId: string;
    list: readonly ChatGoalRecord[] | undefined;
  }>({ chatId: "", list: undefined });

  const pageGoal = page?.goal;
  const goalKey =
    pageGoal?.kind === "goal"
      ? `${pageGoal.snapshot.objective}:${pageGoal.snapshot.status}:${pageGoal.snapshot.progress?.iterations ?? 0}`
      : (pageGoal?.kind ?? "");

  useEffect(() => {
    if (!chatId) return;
    let live = true;
    let unsub: (() => void) | undefined;
    void import("../../shared/state/overviewStore")
      .then(({ useOverviewStore }) => {
        if (!live) return;
        setStoredState({
          chatId,
          list: useOverviewStore.getState().goalsByChat[chatId],
        });
        unsub = useOverviewStore.subscribe((s) => {
          if (live) setStoredState({ chatId, list: s.goalsByChat[chatId] });
        });
        void useOverviewStore.getState().refreshChatGoals(chatId);
      })
      .catch(() => undefined);
    return () => {
      live = false;
      unsub?.();
    };
  }, [chatId, goalKey]);
  const stored = storedState.chatId === chatId ? storedState.list : undefined;
  const goals = useMemo<readonly ChatGoalRecord[]>(() => {
    const list = [...(stored ?? [])];
    if (pageGoal?.kind === "goal") {
      const snap = pageGoal.snapshot;
      const liveStatus =
        snap.status === "complete"
          ? "completed"
          : snap.status === "active"
            ? "active"
            : "paused";
      const existingIndex = list.findIndex(
        (g) => g.objective === snap.objective,
      );
      const liveRecord: ChatGoalRecord = {
        id: existingIndex >= 0 ? list[existingIndex]!.id : "live-goal",
        objective: snap.objective,
        status: liveStatus,
        iterations: snap.progress?.iterations ?? 0,
        createdAtMs:
          existingIndex >= 0
            ? list[existingIndex]!.createdAtMs
            : Number.MAX_SAFE_INTEGER,
        lastReason: snap.progress?.lastReason ?? null,
      };
      if (existingIndex >= 0) list[existingIndex] = liveRecord;
      else list.unshift(liveRecord);
    }
    return list.sort((a, b) => {
      const aActive = a.status === "active" || a.status === "paused" ? 0 : 1;
      const bActive = b.status === "active" || b.status === "paused" ? 0 : 1;
      return aActive - bActive || b.createdAtMs - a.createdAtMs;
    });
  }, [stored, pageGoal]);

  if (!goals.length) return null;

  const visible =
    showAll || goals.length <= MAX_COLLAPSED
      ? goals
      : goals.slice(0, MAX_COLLAPSED);

  return (
    <section aria-label="Goals">
      <button
        type="button"
        className="agent-overview__section-toggle"
        aria-expanded={!collapsed}
        onClick={() => setCollapsed((v) => !v)}
      >
        {collapsed ? (
          <ChevronRight size={13} aria-hidden="true" />
        ) : (
          <ChevronDown size={13} aria-hidden="true" />
        )}
        <span>Goals</span>
        <span className="agent-overview__badge">{goals.length}</span>
      </button>
      {!collapsed ? (
        <>
          {visible.map((goal) => {
            const isCompleted = goal.status === "completed";
            return (
              <div
                key={goal.id}
                className="overview-goals__row"
                title={goal.objective}
              >
                <span
                  className="overview-goals__dot"
                  data-status={goal.status}
                  aria-hidden="true"
                >
                  {isCompleted ? <Check size={13} /> : <CircleDot size={13} />}
                </span>
                <div className="overview-goals__copy">
                  <span className="overview-goals__objective">
                    {goal.objective}
                  </span>
                  <span className="overview-goals__meta">
                    {goal.status}
                    {goal.iterations > 0 ? ` · ${goal.iterations} iter` : ""}
                    {goal.lastReason ? ` · ${goal.lastReason}` : ""}
                  </span>
                </div>
              </div>
            );
          })}
          {goals.length > MAX_COLLAPSED ? (
            <button
              type="button"
              className="agent-task-header__view-all"
              onClick={() => setShowAll((v) => !v)}
            >
              {showAll ? "See less" : "See all"}
            </button>
          ) : null}
        </>
      ) : null}
    </section>
  );
}
