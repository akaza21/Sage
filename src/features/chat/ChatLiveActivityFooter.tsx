import { useEffect, useMemo, useRef, useState } from "react";
import type { AcpChatPage } from "../../domain/acp/acpProjection";
import type { SessionActivity } from "../../domain/acp/acpSessionSurface";
import { decodeSessionSurface } from "../../services/acpSessionSurface";
import { openSubagentTab } from "./state/agentArtifactOwnerCurrent";
import {
  ChatLiveActivityPopover,
  type RunningSubagentEntry,
} from "./ChatLiveActivityPopover";
import "./chat-live-activity.css";

function extractRunningSubagents(
  page: AcpChatPage | null,
): RunningSubagentEntry[] {
  if (!page || !page.currentSessionId) return [];
  const currentSession = page.sessions.find(
    (s) => s.id === page.currentSessionId,
  );
  if (
    !currentSession ||
    (currentSession.state !== "active" && currentSession.state !== "ready")
  )
    return [];
  const byKey = new Map<string, RunningSubagentEntry & { running: boolean }>();
  for (const turn of page.turns.slice(-64)) {
    if (turn.sessionId !== page.currentSessionId) continue;
    for (const item of turn.items) {
      if (item.kind !== "collaboration") continue;
      const states = new Map(item.payload.agentStates ?? []);
      const keys = item.payload.agentKeys ?? [];
      const labels = item.payload.receiverLabels ?? [];
      keys.forEach((agentKey, index) => {
        const state = states.get(agentKey);
        const running =
          state === "running" ||
          state === "pendingInit" ||
          (!state && item.lifecycle === "streaming");
        byKey.set(agentKey, {
          key: agentKey,
          label: labels[index] || item.payload.label || "Subagent",
          itemId: item.id,
          agentKey,
          owner: {
            projectId: page.projectId,
            chatId: page.chatId,
            sessionId: turn.sessionId,
          },
          running,
        });
      });
    }
  }
  return [...byKey.values()].filter((entry) => entry.running);
}

function summaryText(
  taskCount: number,
  subagentCount: number,
  hasActiveGoal: boolean,
): string {
  const parts: string[] = [];
  if (taskCount > 0) {
    parts.push(`${taskCount} ${taskCount === 1 ? "task" : "tasks"} running`);
  }
  if (subagentCount > 0) {
    parts.push(
      `${subagentCount} ${subagentCount === 1 ? "subagent" : "subagents"} running`,
    );
  }
  if (hasActiveGoal) {
    parts.push("1 active goal");
  }
  return parts.join(", ");
}

export function ChatLiveActivityFooter({
  chatId,
  page,
}: {
  chatId: string | null;
  page: AcpChatPage | null;
}) {
  const [showFooter, setShowFooter] = useState(true);

  useEffect(() => {
    let live = true;
    let unsubscribe: (() => void) | undefined;
    void import("../../shared/state/overviewStore")
      .then(({ useOverviewStore }) => {
        if (!live) return;
        setShowFooter(
          useOverviewStore.getState().preferences.showActiveTasksFooter,
        );
        unsubscribe = useOverviewStore.subscribe((state) => {
          if (live) setShowFooter(state.preferences.showActiveTasksFooter);
        });
        void useOverviewStore.getState().loadPreferences();
      })
      .catch(() => undefined);
    return () => {
      live = false;
      unsubscribe?.();
    };
  }, []);

  const runningTasks = useMemo(() => {
    const surface = decodeSessionSurface(page?.sessionSurface);
    return (
      surface?.activities.filter(
        (act) => act.kind === "backgroundTask" && act.state === "running",
      ) ?? []
    );
  }, [page?.sessionSurface]);

  const runningSubagents = useMemo(() => extractRunningSubagents(page), [page]);

  const activeGoalObjective =
    page?.goal?.kind === "goal" && page.goal.snapshot.status === "active"
      ? page.goal.snapshot.objective
      : null;

  const readableOutput = Boolean(
    page?.sessions.some(
      (s) =>
        s.id === page.currentSessionId &&
        s.capabilities?.backgroundTaskOutputRead === true,
    ),
  );

  const totalCount =
    runningTasks.length +
    runningSubagents.length +
    (activeGoalObjective ? 1 : 0);

  if (!chatId || !showFooter || totalCount === 0) return null;

  return (
    <ChatLiveActivityFooterBody
      chatId={chatId}
      runningTasks={runningTasks}
      runningSubagents={runningSubagents}
      activeGoalObjective={activeGoalObjective}
      readableOutput={readableOutput}
    />
  );
}

function ChatLiveActivityFooterBody({
  chatId,
  runningTasks,
  runningSubagents,
  activeGoalObjective,
  readableOutput,
}: {
  chatId: string;
  runningTasks: readonly SessionActivity[];
  runningSubagents: readonly RunningSubagentEntry[];
  activeGoalObjective: string | null;
  readableOutput: boolean;
}) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const hoverTimerRef = useRef<number | null>(null);
  const openedByHoverRef = useRef(false);

  useEffect(
    () => () => {
      if (hoverTimerRef.current !== null)
        window.clearTimeout(hoverTimerRef.current);
    },
    [],
  );

  useEffect(() => {
    if (!open) return;
    const onDown = (event: PointerEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    window.addEventListener("pointerdown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointerdown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const label = summaryText(
    runningTasks.length,
    runningSubagents.length,
    Boolean(activeGoalObjective),
  );
  const singleSubagent =
    runningTasks.length === 0 &&
    !activeGoalObjective &&
    runningSubagents.length === 1
      ? runningSubagents[0]!
      : null;

  const clearHover = () => {
    if (hoverTimerRef.current !== null) {
      window.clearTimeout(hoverTimerRef.current);
      hoverTimerRef.current = null;
    }
  };

  return (
    <div
      ref={rootRef}
      className="chat-live-activity"
      onMouseEnter={() => {
        clearHover();
        hoverTimerRef.current = window.setTimeout(() => {
          openedByHoverRef.current = true;
          setOpen(true);
        }, 150);
      }}
      onMouseLeave={() => {
        clearHover();
        if (openedByHoverRef.current) {
          openedByHoverRef.current = false;
          setOpen(false);
        }
      }}
    >
      <button
        type="button"
        className="chat-live-activity__trigger"
        aria-expanded={open}
        onClick={() => {
          clearHover();
          if (singleSubagent) {
            openSubagentTab({
              owner: singleSubagent.owner,
              itemId: singleSubagent.itemId,
              agentKey: singleSubagent.agentKey,
              label: singleSubagent.label,
            });
            openedByHoverRef.current = false;
            setOpen(false);
            return;
          }
          if (open && openedByHoverRef.current) {
            openedByHoverRef.current = false;
            return;
          }
          openedByHoverRef.current = false;
          setOpen((prev) => !prev);
        }}
      >
        <span className="chat-live-activity__dot" aria-hidden="true" />
        <span>{label}</span>
      </button>
      {open ? (
        <ChatLiveActivityPopover
          chatId={chatId}
          tasks={runningTasks}
          subagents={runningSubagents}
          activeGoalObjective={activeGoalObjective}
          readableOutput={readableOutput}
          onClose={() => setOpen(false)}
        />
      ) : null}
    </div>
  );
}
