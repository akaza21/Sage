import type { CSSProperties } from "react";
import { ChevronDown, ChevronRight } from "../../ui/leanIcons";
import {
  HISTORY_WINDOWS,
  categoryLabel,
  categoryTone,
  chartBarHeight,
  cpuScaleMax,
  formatBytes,
  formatCpuTime,
  formatRate,
  type ResourceHistoryResponse,
  type ResourceProcessSample,
} from "./resourceTelemetryModel";

export function ResourceTimelineCard({
  history,
  windowMs,
  onWindowChange,
}: {
  history: ResourceHistoryResponse | null;
  windowMs: number;
  onWindowChange: (nextWindowMs: number) => void;
}) {
  const buckets = history?.buckets ?? [];
  const maxCpu = cpuScaleMax(buckets);
  const maxIo = Math.max(
    1,
    ...buckets.map((bucket) => bucket.ioReadBytes + bucket.ioWriteBytes),
  );

  return (
    <section className="resources-card" aria-label="Resource timeline">
      <div className="resources-card__head">
        <div className="resources-card__title-group">
          <h3 className="resources-card__title">Resource timeline</h3>
          <span className="resources-card__subtitle">
            Rolling CPU and I/O history
          </span>
        </div>
        <div
          className="resources-segmented"
          role="group"
          aria-label="Resource history window"
        >
          {HISTORY_WINDOWS.map((option) => (
            <button
              key={option.windowMs}
              type="button"
              className="resources-segmented__btn"
              aria-pressed={windowMs === option.windowMs}
              onClick={() => onWindowChange(option.windowMs)}
            >
              {option.label}
            </button>
          ))}
        </div>
      </div>

      <div className="resources-chart-wrap">
        <div className="resources-legend">
          <span className="resources-legend__item">
            <span
              className="resources-legend__swatch resources-legend__swatch--cpu"
              aria-hidden="true"
            />
            CPU average
          </span>
          <span className="resources-legend__item">
            <span
              className="resources-legend__swatch resources-legend__swatch--read"
              aria-hidden="true"
            />
            I/O reads
          </span>
          <span className="resources-legend__item">
            <span
              className="resources-legend__swatch resources-legend__swatch--write"
              aria-hidden="true"
            />
            I/O writes
          </span>
        </div>
        {history && buckets.length > 0 ? (
          <div
            className="resources-chart"
            role="img"
            aria-label="CPU and I/O timeline"
            // A bar is never wider than its share of the window, so the first
            // samples don't stretch across the whole chart.
            style={
              {
                "--chart-slots":
                  history.bucketMs > 0
                    ? Math.max(1, history.windowMs / history.bucketMs)
                    : Math.max(1, buckets.length),
              } as CSSProperties
            }
          >
            {buckets.map((bucket) => {
              const cpuH = chartBarHeight(bucket.avgCpuPercent, maxCpu, 3);
              const readH = chartBarHeight(bucket.ioReadBytes, maxIo, 2);
              const writeH = chartBarHeight(bucket.ioWriteBytes, maxIo, 2);
              const summary = `CPU avg ${bucket.avgCpuPercent.toFixed(1)}% (peak ${bucket.maxCpuPercent.toFixed(1)}%) · Mem ${formatBytes(bucket.avgRssBytes)} · Read ${formatBytes(bucket.ioReadBytes)} · Write ${formatBytes(bucket.ioWriteBytes)}`;
              return (
                <div
                  key={bucket.bucketStartMs}
                  className="resources-chart__bucket"
                  title={summary}
                >
                  <span
                    className="resources-bar resources-bar--cpu"
                    style={{ height: `${cpuH}%` }}
                  />
                  <span
                    className="resources-bar resources-bar--read"
                    style={{ height: `${readH}%` }}
                  />
                  <span
                    className="resources-bar resources-bar--write"
                    style={{ height: `${writeH}%` }}
                  />
                </div>
              );
            })}
          </div>
        ) : (
          <div className="resources-empty">
            Timeline fills automatically while this page is open.
          </div>
        )}
      </div>

      {history && history.topProcesses.length > 0 ? (
        <div className="resources-table-wrap">
          <table className="resources-table">
            <thead>
              <tr>
                <th>Top process</th>
                <th>Category</th>
                <th className="resources-num">Avg CPU</th>
                <th className="resources-num">Peak Mem</th>
                <th className="resources-num">Read</th>
                <th className="resources-num">Write</th>
                <th className="resources-num">PID</th>
              </tr>
            </thead>
            <tbody>
              {history.topProcesses.map((proc) => (
                <tr key={proc.identityKey}>
                  <td className="resources-proc-name">{proc.name}</td>
                  <td className="resources-muted">
                    {categoryLabel(proc.category, proc.harnessGroup)}
                  </td>
                  <td className="resources-num">
                    {proc.avgCpuPercent.toFixed(1)}%
                  </td>
                  <td className="resources-num">
                    {formatBytes(proc.peakRssBytes)}
                  </td>
                  <td className="resources-num">
                    {formatBytes(proc.ioReadBytes)}
                  </td>
                  <td className="resources-num">
                    {formatBytes(proc.ioWriteBytes)}
                  </td>
                  <td className="resources-num resources-muted">{proc.pid}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
    </section>
  );
}

export function ResourceProcessTreeCard({
  totalCount,
  processes,
  parentKeys,
  collapsed,
  onToggle,
}: {
  totalCount: number;
  processes: readonly ResourceProcessSample[];
  parentKeys: ReadonlySet<string>;
  collapsed: ReadonlySet<string>;
  onToggle: (identityKey: string) => void;
}) {
  return (
    <section className="resources-card" aria-label="Live process tree">
      <div className="resources-card__head">
        <div className="resources-card__title-group">
          <h3 className="resources-card__title">Live process tree</h3>
          <span className="resources-badge">{totalCount} tracked</span>
        </div>
        <span className="resources-card__subtitle">
          Includes Sage, WebView, terminals, and spawned harness SDKs
        </span>
      </div>

      <div className="resources-table-wrap">
        <table className="resources-table">
          <thead>
            <tr>
              <th>Process</th>
              <th>Category</th>
              <th className="resources-num">CPU</th>
              <th className="resources-num">CPU Time</th>
              <th className="resources-num">Memory</th>
              <th className="resources-num">Read/s</th>
              <th className="resources-num">Write/s</th>
              <th className="resources-num">Read Total</th>
              <th className="resources-num">Write Total</th>
              <th className="resources-num">PID</th>
            </tr>
          </thead>
          <tbody>
            {processes.length === 0 ? (
              <tr>
                <td colSpan={10} className="resources-empty">
                  Waiting for live process sample…
                </td>
              </tr>
            ) : (
              processes.map((proc) => {
                const hasKids = parentKeys.has(proc.identityKey);
                const isCollapsed = collapsed.has(proc.identityKey);
                const tone = categoryTone(proc.category);
                const indent = `${Math.min(proc.depth, 6) * 14}px`;
                return (
                  <tr key={proc.identityKey}>
                    <td>
                      <div
                        className="resources-tree-cell"
                        style={{ "--tree-indent": indent } as CSSProperties}
                      >
                        {hasKids ? (
                          <button
                            type="button"
                            className="resources-tree-toggle"
                            aria-label={
                              isCollapsed
                                ? `Expand ${proc.name}`
                                : `Collapse ${proc.name}`
                            }
                            aria-expanded={!isCollapsed}
                            onClick={() => onToggle(proc.identityKey)}
                          >
                            {isCollapsed ? (
                              <ChevronRight size={12} aria-hidden="true" />
                            ) : (
                              <ChevronDown size={12} aria-hidden="true" />
                            )}
                          </button>
                        ) : (
                          <span
                            className="resources-tree-spacer"
                            aria-hidden="true"
                          />
                        )}
                        <span
                          className={`resources-dot resources-dot--${tone}`}
                          aria-hidden="true"
                        />
                        <span
                          className="resources-proc-name"
                          title={proc.command || proc.name}
                        >
                          {proc.name}
                        </span>
                      </div>
                    </td>
                    <td className="resources-muted">
                      {categoryLabel(proc.category, proc.harnessGroup)}
                    </td>
                    <td className="resources-num">
                      {proc.cpuPercent.toFixed(1)}%
                    </td>
                    <td className="resources-num">
                      {formatCpuTime(proc.cpuTimeMs)}
                    </td>
                    <td className="resources-num">
                      {formatBytes(proc.rssBytes)}
                    </td>
                    <td className="resources-num">
                      {formatRate(proc.ioReadBytesPerSecond)}
                    </td>
                    <td className="resources-num">
                      {formatRate(proc.ioWriteBytesPerSecond)}
                    </td>
                    <td className="resources-num resources-muted">
                      {formatBytes(proc.ioReadBytesTotal)}
                    </td>
                    <td className="resources-num resources-muted">
                      {formatBytes(proc.ioWriteBytesTotal)}
                    </td>
                    <td className="resources-num resources-muted">
                      {proc.pid}
                    </td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>
    </section>
  );
}
