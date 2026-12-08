import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorMessage } from "../../domain/errors";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import {
  getResourceTelemetryHistory,
  getResourceTelemetrySnapshot,
  setResourceMonitorActive,
} from "./api/resourceTelemetryApi";
import { Notice } from "../../ui/Notice";
import { SettingsRow } from "./SettingsRow";
import { RefreshCw } from "../../ui/leanIcons";
import {
  HISTORY_WINDOWS,
  SAMPLE_INTERVAL_MS,
  formatBytes,
  formatCpuTime,
  formatDurationMicros,
  formatRate,
  formatRelativeAge,
  ioSemanticsLabel,
  processHasChildren,
  visibleProcesses,
  type ResourceAggregate,
  type ResourceHistoryResponse,
  type ResourceSnapshot,
} from "./resourceTelemetryModel";
import {
  ResourceProcessTreeCard,
  ResourceTimelineCard,
} from "./SettingsResourcesTables";
import "./settings-resources.css";

function GroupCard({
  title,
  accent,
  aggregate,
}: {
  title: string;
  accent: "app" | "harness" | "webview";
  aggregate: ResourceAggregate;
}) {
  const countLabel =
    aggregate.processCount === 1
      ? "1 process"
      : `${aggregate.processCount} processes`;
  return (
    <div className="resources-group">
      <span
        className={`resources-group__accent resources-group__accent--${accent}`}
        aria-hidden="true"
      />
      <div className="resources-group__head">
        <span className="resources-group__title">{title}</span>
        <span className="resources-group__count">{countLabel}</span>
      </div>
      <div className="resources-group__metrics">
        <div>
          <div className="resources-metric__label">CPU</div>
          <div className="resources-metric__value">
            {aggregate.currentCpuPercent.toFixed(1)}%
          </div>
        </div>
        <div>
          <div className="resources-metric__label">Memory</div>
          <div className="resources-metric__value">
            {formatBytes(aggregate.currentRssBytes)}
          </div>
        </div>
        <div>
          <div className="resources-metric__label">Read</div>
          <div className="resources-metric__value">
            {formatRate(aggregate.ioReadBytesPerSecond)}
          </div>
        </div>
        <div>
          <div className="resources-metric__label">Write</div>
          <div className="resources-metric__value">
            {formatRate(aggregate.ioWriteBytesPerSecond)}
          </div>
        </div>
      </div>
    </div>
  );
}

export function SettingsResourcesPage() {
  const native = isTauriRuntime();
  const [snapshot, setSnapshot] = useState<ResourceSnapshot | null>(null);
  const [history, setHistory] = useState<ResourceHistoryResponse | null>(null);
  const [windowMs, setWindowMs] = useState<number>(HISTORY_WINDOWS[1].windowMs);
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const [showActiveTasksFooter, setShowActiveTasksFooter] = useState(true);
  useEffect(() => {
    let live = true;
    let unsub: (() => void) | undefined;
    void import("../../shared/state/overviewStore")
      .then(({ useOverviewStore }) => {
        if (!live) return;
        setShowActiveTasksFooter(
          useOverviewStore.getState().preferences.showActiveTasksFooter,
        );
        unsub = useOverviewStore.subscribe((s) => {
          if (live)
            setShowActiveTasksFooter(s.preferences.showActiveTasksFooter);
        });
        void useOverviewStore.getState().loadPreferences();
      })
      .catch(() => undefined);
    return () => {
      live = false;
      unsub?.();
    };
  }, []);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const inFlight = useRef(false);
  const windowRef = useRef(windowMs);

  const poll = useCallback(async (manual: boolean) => {
    if (inFlight.current) return;
    inFlight.current = true;
    if (manual) setRefreshing(true);
    try {
      const nextSnapshot = await getResourceTelemetrySnapshot();
      const nextHistory = await getResourceTelemetryHistory(windowRef.current);
      setSnapshot(nextSnapshot);
      setHistory(nextHistory);
      setNowMs(Date.now());
      setError(null);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      inFlight.current = false;
      if (manual) setRefreshing(false);
    }
  }, []);

  useEffect(() => {
    if (!native) return;
    let alive = true;
    void setResourceMonitorActive(true)
      .then(() => {
        if (alive) return poll(false);
      })
      .catch((cause) => {
        if (alive) setError(errorMessage(cause));
      });
    const sampleTimer = window.setInterval(() => {
      if (document.visibilityState === "visible") void poll(false);
    }, SAMPLE_INTERVAL_MS);
    const clockTimer = window.setInterval(() => {
      if (document.visibilityState === "visible") setNowMs(Date.now());
    }, 1_000);
    return () => {
      alive = false;
      window.clearInterval(sampleTimer);
      window.clearInterval(clockTimer);
      void setResourceMonitorActive(false).catch(() => {});
    };
  }, [native, poll]);

  const handleWindowChange = (nextWindowMs: number) => {
    windowRef.current = nextWindowMs;
    setWindowMs(nextWindowMs);
    if (!native) return;
    void getResourceTelemetryHistory(nextWindowMs)
      .then((next) => setHistory(next))
      .catch((cause) => setError(errorMessage(cause)));
  };

  const toggleNode = (identityKey: string) => {
    setCollapsed((current) => {
      const next = new Set(current);
      if (next.has(identityKey)) next.delete(identityKey);
      else next.add(identityKey);
      return next;
    });
  };

  const parentKeys = useMemo(
    () =>
      snapshot ? processHasChildren(snapshot.processes) : new Set<string>(),
    [snapshot],
  );
  const shownProcesses = useMemo(
    () => (snapshot ? visibleProcesses(snapshot.processes, collapsed) : []),
    [snapshot, collapsed],
  );

  if (!native) {
    return (
      <Notice
        identity="settings:resources-desktop-only"
        severity="info"
        message="Live resource monitoring is available in the desktop app."
      />
    );
  }

  return (
    <div className="resources-page">
      {error ? (
        <Notice
          identity="settings:resources-error"
          severity="warning"
          message={error}
          action={{ label: "Retry", onClick: () => void poll(true) }}
        />
      ) : null}

      <section className="resources-card" aria-label="Resource monitor">
        <div className="resources-card__head">
          <div className="resources-card__title-group">
            <h3 className="resources-card__title">Resource monitor</h3>
            <span className="resources-badge resources-badge--live">
              <span
                className="resources-dot resources-dot--live"
                aria-hidden="true"
              />
              Sampling every 2s
            </span>
          </div>
          <div className="resources-card__actions">
            <span className="resources-card__subtitle">
              {snapshot
                ? formatRelativeAge(snapshot.sampledAtMs, nowMs)
                : "Collecting initial sample…"}
            </span>
            <button
              type="button"
              className="agent-settings__action"
              disabled={refreshing}
              onClick={() => void poll(true)}
            >
              <RefreshCw size={12} aria-hidden="true" />
              Refresh
            </button>
          </div>
        </div>

        <div className="resources-kpi-grid">
          <div className="resources-kpi">
            <div className="resources-kpi__label">Current CPU</div>
            <div className="resources-kpi__value">
              {snapshot ? `${snapshot.all.currentCpuPercent.toFixed(1)}%` : "—"}
            </div>
            <div className="resources-kpi__detail">
              {snapshot
                ? `Observed ${formatCpuTime(snapshot.all.observedCpuTimeMs)}`
                : "Across all tracked processes"}
            </div>
          </div>
          <div className="resources-kpi">
            <div className="resources-kpi__label">Resident memory</div>
            <div className="resources-kpi__value">
              {snapshot ? formatBytes(snapshot.all.currentRssBytes) : "—"}
            </div>
            <div className="resources-kpi__detail">
              {snapshot
                ? `Peak ${formatBytes(snapshot.all.peakRssBytes)}`
                : "Working set / RSS"}
            </div>
          </div>
          <div className="resources-kpi">
            <div className="resources-kpi__label">Processes</div>
            <div className="resources-kpi__value">
              {snapshot ? snapshot.all.processCount : "—"}
            </div>
            <div className="resources-kpi__detail">
              {snapshot
                ? `+${snapshot.all.processStarts} started / -${snapshot.all.processExits} exited`
                : "Sage tree & children"}
            </div>
          </div>
          <div className="resources-kpi">
            <div className="resources-kpi__label">Read rate</div>
            <div className="resources-kpi__value">
              {snapshot ? formatRate(snapshot.all.ioReadBytesPerSecond) : "—"}
            </div>
            <div className="resources-kpi__detail">
              {snapshot
                ? `Total ${formatBytes(snapshot.all.ioReadBytesTotal)}`
                : "I/O read throughput"}
            </div>
          </div>
          <div className="resources-kpi">
            <div className="resources-kpi__label">Write rate</div>
            <div className="resources-kpi__value">
              {snapshot ? formatRate(snapshot.all.ioWriteBytesPerSecond) : "—"}
            </div>
            <div className="resources-kpi__detail">
              {snapshot
                ? `Total ${formatBytes(snapshot.all.ioWriteBytesTotal)} · ${ioSemanticsLabel(snapshot.ioSemantics)}`
                : "I/O write throughput"}
            </div>
          </div>
          <div className="resources-kpi">
            <div className="resources-kpi__label">Monitor overhead</div>
            <div className="resources-kpi__value">
              {snapshot
                ? formatDurationMicros(snapshot.collectionDurationMicros)
                : "—"}
            </div>
            <div className="resources-kpi__detail">
              {snapshot
                ? `${snapshot.retainedProcessCount} retained / ${snapshot.scannedProcessCount} scanned`
                : "Sleeps when closed"}
            </div>
          </div>
        </div>

        {snapshot ? (
          <div className="resources-groups">
            <GroupCard
              title="App + agents"
              accent="app"
              aggregate={snapshot.appAndAgents}
            />
            <GroupCard
              title="Harnesses"
              accent="harness"
              aggregate={snapshot.harnesses}
            />
            <GroupCard
              title="WebView"
              accent="webview"
              aggregate={snapshot.webview}
            />
          </div>
        ) : null}
      </section>

      <ResourceTimelineCard
        history={history}
        windowMs={windowMs}
        onWindowChange={handleWindowChange}
      />

      <ResourceProcessTreeCard
        totalCount={snapshot?.processes.length ?? 0}
        processes={shownProcesses}
        parentKeys={parentKeys}
        collapsed={collapsed}
        onToggle={toggleNode}
      />

      <section className="appearance-section" aria-label="Live Activity">
        <h4>Live Activity</h4>
        <div className="agent-settings__card">
          <SettingsRow
            title="Show active tasks below prompt"
            description="Show a compact live activity bar above the composer while tasks, subagents, or goals are running."
          >
            <input
              className="switch"
              type="checkbox"
              role="switch"
              aria-label="Show active tasks below prompt"
              checked={showActiveTasksFooter}
              onChange={(event) => {
                const next = event.target.checked;
                setShowActiveTasksFooter(next);
                void import("../../shared/state/overviewStore")
                  .then(({ useOverviewStore }) =>
                    useOverviewStore
                      .getState()
                      .updatePreferences({ showActiveTasksFooter: next }),
                  )
                  .catch(() => undefined);
              }}
            />
          </SettingsRow>
        </div>
      </section>
    </div>
  );
}

export default SettingsResourcesPage;
