import { useEffect, useMemo, useState } from "react";
import type { AcpChatPage, ProjectGeneration } from "../../domain/acp";
import type { OverviewBackgroundTerminal } from "../../services/overviewPreferences";
import {
  controlAcpSession,
  decodeSessionSurface,
} from "../../services/acpSessionSurface";
import { ChevronDown, ChevronRight } from "../../ui/leanIcons";
import { openBackgroundTaskView } from "../../shared/state/agentPaneViewOpen";
import { useProjectGeneration } from "../../app/workbenchReads";
import "./overview-extensions.css";

const MAX_COLLAPSED_BG_TASKS = 4;
const loadOverviewStore = () => import("../../shared/state/overviewStore");

const STATE_LABEL = {
  running: "Running",
  completed: "Done",
  failed: "Failed",
  cancelled: "Stopped",
} as const;

export function OverviewBackgroundTasks({
  chatId,
  page,
}: {
  chatId: string;
  page: AcpChatPage | null;
}) {
  const projectGeneration = useProjectGeneration();
  const [collapsed, setCollapsed] = useState(false);
  const [showAll, setShowAll] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [termState, setTermState] = useState<{
    key: string;
    list: readonly OverviewBackgroundTerminal[];
  }>({ key: "", list: [] });
  const [tip, setTip] = useState<{
    key: string;
    cmd: string;
    progress?: string | null;
    x: number;
    y: number;
  } | null>(null);

  const currentSession = page?.sessions.find(
    ({ id }) => id === page.currentSessionId,
  );
  const readable =
    currentSession?.capabilities?.backgroundTaskOutputRead === true;
  const nativeTerminals =
    currentSession?.capabilities?.nativeBackgroundTerminals === true;

  const requestScope =
    page?.projectId &&
    projectGeneration != null &&
    currentSession?.id &&
    currentSession.runtimeEpoch
      ? {
          projectId: page.projectId,
          projectGeneration: String(projectGeneration) as ProjectGeneration,
          chatId: page.chatId,
          sessionId: currentSession.id,
          runtimeEpoch: currentSession.runtimeEpoch,
        }
      : null;

  const scopeKey =
    nativeTerminals && requestScope
      ? `${requestScope.projectId}:${requestScope.projectGeneration}:${requestScope.chatId}:${requestScope.sessionId}:${requestScope.runtimeEpoch}`
      : "";

  useEffect(() => {
    if (!scopeKey || !requestScope) return;
    let live = true;
    void loadOverviewStore()
      .then(({ listOverviewTerminals }) => listOverviewTerminals(requestScope))
      .then((list) => {
        if (live) setTermState({ key: scopeKey, list });
      })
      .catch(() => {
        if (live) setTermState({ key: scopeKey, list: [] });
      });
    return () => {
      live = false;
    };
  }, [
    scopeKey,
    requestScope?.projectId,
    requestScope?.projectGeneration,
    requestScope?.chatId,
    requestScope?.sessionId,
    requestScope?.runtimeEpoch,
  ]);

  const terminals = termState.key === scopeKey ? termState.list : [];
  const activeTip = tip?.key === scopeKey ? tip : null;

  const decoded = useMemo(
    () => decodeSessionSurface(page?.sessionSurface),
    [page?.sessionSurface],
  );
  const surfaceTasks =
    decoded?.activities.filter(
      (activity) =>
        activity.kind === "backgroundTask" ||
        (activity.kind === "subagent" &&
          activity.stoppable &&
          activity.state === "running"),
    ) ?? [];

  const unified = [
    ...terminals.map((term) => ({
      key: `term:${term.handle}`,
      kind: "backgroundTask" as const,
      label: term.command,
      state: "running" as const,
      progress: null as string | null,
      commandLine: term.command,
      stoppable: true,
      handle: term.handle as string | null,
    })),
    ...surfaceTasks.map((act) => ({
      ...act,
      handle: null as string | null,
    })),
  ].sort(
    (a, b) => (a.state === "running" ? 0 : 1) - (b.state === "running" ? 0 : 1),
  );

  if (unified.length === 0) return null;

  const visible =
    showAll || unified.length <= MAX_COLLAPSED_BG_TASKS
      ? unified
      : unified.slice(0, MAX_COLLAPSED_BG_TASKS);

  const stopRow = async (item: (typeof unified)[number]) => {
    if (!requestScope || stopping) return;
    setStopping(true);
    try {
      if (item.handle) {
        const { stopOverviewTerminal } = await loadOverviewStore();
        await stopOverviewTerminal(requestScope, item.handle);
        setTermState((prev) =>
          prev.key === scopeKey
            ? {
                key: scopeKey,
                list: prev.list.filter((t) => t.handle !== item.handle),
              }
            : prev,
        );
      } else {
        await controlAcpSession({
          ...requestScope,
          control: { kind: "stopActivity", activityKey: item.key },
        });
      }
    } catch {
      // Next session surface snapshot reconciles state.
    } finally {
      setStopping(false);
    }
  };

  return (
    <section aria-label="Background tasks">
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
        <span>Background tasks</span>
        <span className="agent-overview__badge">{unified.length}</span>
      </button>
      {collapsed ? null : (
        <>
          <ul className="acp-session-surface__activities acp-bg-list">
            {visible.map((activity) => {
              const title =
                activity.kind === "subagent"
                  ? `Subagent: ${activity.label}`
                  : activity.label;
              const canOpenOutput =
                readable &&
                activity.kind === "backgroundTask" &&
                !activity.handle;
              const cmd = activity.commandLine || null;
              const showHover = (el: HTMLElement) => {
                if (!cmd) return;
                const r = el.getBoundingClientRect();
                setTip({
                  key: scopeKey,
                  cmd,
                  progress: activity.progress,
                  x: r.left,
                  y: r.top,
                });
              };
              return (
                <li
                  key={activity.key}
                  className="acp-bg-row"
                  data-state={activity.state}
                  onMouseEnter={(e) => showHover(e.currentTarget)}
                  onMouseLeave={() => setTip(null)}
                  onFocus={(e) => showHover(e.currentTarget)}
                  onBlur={() => setTip(null)}
                >
                  <button
                    type="button"
                    className="acp-bg-row__open"
                    aria-label={
                      canOpenOutput ? `Show output of ${activity.label}` : title
                    }
                    title={cmd ?? title}
                    onClick={() => {
                      if (canOpenOutput) {
                        openBackgroundTaskView(
                          chatId,
                          activity.key,
                          activity.label,
                        );
                      }
                    }}
                  >
                    <span className="acp-bg-row__glyph" aria-hidden="true">
                      {activity.state === "running" ? (
                        <i className="acp-ss-ico" />
                      ) : (
                        ">_"
                      )}
                    </span>
                    <span className="acp-bg-row__label">{title}</span>
                  </button>
                  {activity.stoppable && activity.state === "running" ? (
                    <button
                      type="button"
                      className="acp-bg-row__stop"
                      aria-label="Stop"
                      title="Stop task"
                      disabled={stopping}
                      onClick={() => void stopRow(activity)}
                    >
                      <span
                        className="acp-bg-row__stop-sq"
                        aria-hidden="true"
                      />
                    </button>
                  ) : (
                    <span className="acp-ss-tag">
                      {STATE_LABEL[activity.state]}
                    </span>
                  )}
                </li>
              );
            })}
          </ul>
          {unified.length > MAX_COLLAPSED_BG_TASKS ? (
            <button
              type="button"
              className="acp-ss-see-all"
              onClick={() => setShowAll((prev) => !prev)}
            >
              {showAll ? "Show less" : "See all"}
            </button>
          ) : null}
          {activeTip ? (
            <div
              className="acp-task-hover-card"
              role="tooltip"
              style={{
                left: Math.max(12, activeTip.x - 332),
                top: Math.max(
                  48,
                  Math.min(window.innerHeight - 180, activeTip.y),
                ),
              }}
            >
              <div>$ {activeTip.cmd}</div>
              {activeTip.progress ? (
                <div className="acp-task-hover-card__progress">
                  {activeTip.progress}
                </div>
              ) : null}
            </div>
          ) : null}
        </>
      )}
    </section>
  );
}
