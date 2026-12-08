import { lazy, Suspense, useEffect, useId, useState } from "react";
import type { AgentTool } from "../../shared/state/chatArtifactsStore";
import { BrowserFavicon } from "../../ui/browserFavicon";
import { TracedFallback } from "../../ui/LazyModuleBoundary";
import {
  browserNewTabData,
  type BrowserNewTabHistory,
  type BrowserSuggestedSites,
} from "./browserSuggestions";
import "./BrowserNewTabHistory.css";

const BrowserNewTab = lazy(() =>
  import("./BrowserNewTab").then((m) => ({ default: m.BrowserNewTab })),
);

function siteMeta(title: string | null | undefined, url: string) {
  let host = url;
  try {
    host = new URL(url).host || url;
  } catch {
    // Keep raw url fallback.
  }
  const label = title?.trim() || host;
  return {
    host,
    label,
    monogram: (
      (title?.trim() || host.replace(/^www\./, "")).trim()[0] ?? "◎"
    ).toUpperCase(),
  };
}

function relativeVisitTime(visitedAt: number, now: number): string {
  const mins = Math.floor(Math.max(0, now - visitedAt) / 60000);
  if (mins < 1) return "just now";
  if (mins < 60) return `${mins}m ago`;
  const hrs = Math.floor(mins / 60);
  return hrs < 24 ? `${hrs}h ago` : `${Math.floor(hrs / 24)}d ago`;
}

export function BrowserNewTabHistorySections({
  history,
  onNavigate,
  onOpenHistory,
}: {
  history: BrowserNewTabHistory;
  onNavigate: (url: string) => void;
  onOpenHistory?: () => void;
}) {
  const id = useId();
  const [now] = useState(Date.now);
  const icon = (cls: string, favicon: string | null, monogram: string) => (
    <span className={`browser-new-tab__${cls}`} aria-hidden="true">
      <BrowserFavicon key={favicon ?? ""} value={favicon} fallback={monogram} />
    </span>
  );
  return (
    <>
      {history.frequent.length > 0 ? (
        <section aria-labelledby={`${id}-f`}>
          <div className="browser-new-tab__section-head">
            <h2 id={`${id}-f`}>Frequently visited</h2>
          </div>
          <div className="browser-new-tab__frequent">
            {history.frequent
              .slice(0, 8)
              .map(({ url, title, favicon, visitCount }) => {
                const { host, label, monogram } = siteMeta(title, url);
                return (
                  <button
                    key={url}
                    type="button"
                    className="browser-new-tab__site-tile"
                    title={`${label} — ${url}`}
                    onClick={() => onNavigate(url)}
                  >
                    {icon("site-icon", favicon, monogram)}
                    <span className="browser-new-tab__site-meta">
                      <span className="browser-new-tab__site-title">
                        {label}
                      </span>
                      <span className="browser-new-tab__site-host">{host}</span>
                    </span>
                    <span
                      className="browser-new-tab__site-count"
                      aria-label={`${visitCount} visits`}
                    >
                      {visitCount}×
                    </span>
                  </button>
                );
              })}
          </div>
        </section>
      ) : null}
      {history.recent.length > 0 ? (
        <section aria-labelledby={`${id}-r`}>
          <div className="browser-new-tab__section-head">
            <h2 id={`${id}-r`}>Recently visited</h2>
            {onOpenHistory ? (
              <button
                type="button"
                className="browser-new-tab__history-link"
                onClick={onOpenHistory}
              >
                Full history
              </button>
            ) : null}
          </div>
          <div className="browser-new-tab__recent">
            {history.recent
              .slice(0, 8)
              .map(({ id: vid, url, title, favicon, visitedAt }) => {
                const { host, label, monogram } = siteMeta(title, url);
                return (
                  <button
                    key={`${vid}:${url}`}
                    type="button"
                    className="browser-new-tab__recent-row"
                    title={url}
                    onClick={() => onNavigate(url)}
                  >
                    {icon("recent-icon", favicon, monogram)}
                    <span className="browser-new-tab__recent-title">
                      {label}
                    </span>
                    <span className="browser-new-tab__recent-host">{host}</span>
                    <span className="browser-new-tab__recent-time">
                      {relativeVisitTime(visitedAt, now)}
                    </span>
                  </button>
                );
              })}
          </div>
        </section>
      ) : null}
    </>
  );
}

export function BrowserNewTabPage({
  scope,
  onNavigate,
  onNewTab,
  onOpenHistory,
  onTool,
  chatAvailable,
  terminalAvailable,
}: {
  scope: string;
  onNavigate: (url: string) => void;
  onNewTab: () => void;
  onOpenHistory: () => void;
  onTool: (tool: AgentTool) => void;
  chatAvailable: boolean;
  terminalAvailable: boolean;
}) {
  const [loaded, setLoaded] = useState<
    [string, BrowserSuggestedSites, BrowserNewTabHistory] | null
  >(null);
  useEffect(() => {
    let active = true;
    void browserNewTabData()
      .then(([sites, history]) => {
        if (active) setLoaded([scope, sites, history]);
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, [scope]);
  const suggestions = loaded?.[0] === scope ? loaded[1] : [];
  const history = loaded?.[0] === scope ? loaded[2] : undefined;
  const hasHistory = Boolean(
    history && (history.frequent.length > 0 || history.recent.length > 0),
  );
  return (
    <Suspense fallback={<TracedFallback surface="new tab" />}>
      <BrowserNewTab
        suggestions={suggestions}
        onNavigate={onNavigate}
        onNewTab={onNewTab}
        onTool={onTool}
        chatAvailable={chatAvailable}
        terminalAvailable={terminalAvailable}
      >
        {hasHistory && history ? (
          <BrowserNewTabHistorySections
            history={history}
            onNavigate={onNavigate}
            onOpenHistory={onOpenHistory}
          />
        ) : null}
      </BrowserNewTab>
    </Suspense>
  );
}
