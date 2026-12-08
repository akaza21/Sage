import { useEffect, useMemo, useState } from "react";
import { ChevronDown, ChevronRight, GitBranch } from "../../ui/leanIcons";
import { SquareArrowOutUpRight } from "../../ui/leanIconNodesLazy";
import type {
  ChatPullRequest,
  PullRequestState,
} from "../../services/overviewPreferences";
import { openPaneBrowser } from "../../features/chat";
import type { TaskPullRequest } from "./taskResourceProjection";
import "./overview-extensions.css";

function normalizePrUrl(raw: string): string | null {
  const match =
    /^https?:\/\/github\.com\/([^/\s]+\/[^/\s]+)\/pull\/(\d+)/i.exec(
      raw.trim(),
    );
  return match ? `https://github.com/${match[1]}/pull/${match[2]}` : null;
}

const MAX_COLLAPSED = 4;

function parseFallbackPr(pr: TaskPullRequest): ChatPullRequest {
  const match = /github\.com\/([^/\s]+\/[^/\s]+)\/pull\/(\d+)/i.exec(pr.url);
  return {
    number: match ? Number(match[2]) : 0,
    repo: match ? match[1]! : pr.label,
    url: pr.url,
    title: null,
    state: "unknown",
  };
}

function PrStateIcon({ state }: { state: PullRequestState }) {
  return (
    <span className="overview-pr__icon" data-state={state} aria-hidden="true">
      <GitBranch size={14} />
    </span>
  );
}

function clampHoverPos(rect: DOMRect) {
  const cardWidth = 320;
  const left = Math.max(12, rect.left - cardWidth - 12);
  const top = Math.max(48, Math.min(window.innerHeight - 230, rect.top - 8));
  return { left, top };
}

export function OverviewPullRequestsSection({
  chatId,
  prs,
  finish,
}: {
  chatId: string;
  prs: readonly TaskPullRequest[];
  finish: (run: () => void) => void;
}) {
  const [collapsed, setCollapsed] = useState(false);
  const [showAll, setShowAll] = useState(false);
  const [hovered, setHovered] = useState<{
    pr: ChatPullRequest;
    left: number;
    top: number;
  } | null>(null);

  const [cachedPrs, setCachedPrs] = useState<
    readonly ChatPullRequest[] | undefined
  >(undefined);

  const urlListKey = useMemo(() => prs.map((p) => p.url).join("\n"), [prs]);

  useEffect(() => {
    if (!chatId || prs.length === 0) return;
    let live = true;
    let unsub: (() => void) | undefined;
    void import("../../shared/state/overviewStore")
      .then(({ useOverviewStore }) => {
        if (!live) return;
        setCachedPrs(useOverviewStore.getState().prsByChat[chatId]);
        unsub = useOverviewStore.subscribe((s) => {
          if (live) setCachedPrs(s.prsByChat[chatId]);
        });
        void useOverviewStore.getState().refreshChatPullRequests(
          chatId,
          prs.map((p) => p.url),
        );
      })
      .catch(() => undefined);
    return () => {
      live = false;
      unsub?.();
    };
  }, [chatId, urlListKey, prs]);

  const merged = useMemo<readonly ChatPullRequest[]>(() => {
    const byUrl = new Map<string, ChatPullRequest>();
    for (const item of cachedPrs ?? []) {
      const key = normalizePrUrl(item.url) ?? item.url;
      byUrl.set(key, item);
    }
    const out: ChatPullRequest[] = [];
    const seen = new Set<string>();
    for (const item of prs) {
      const key = normalizePrUrl(item.url) ?? item.url;
      if (seen.has(key)) continue;
      seen.add(key);
      out.push(byUrl.get(key) ?? parseFallbackPr(item));
    }
    for (const item of cachedPrs ?? []) {
      const key = normalizePrUrl(item.url) ?? item.url;
      if (seen.has(key)) continue;
      seen.add(key);
      out.push(item);
    }
    return out;
  }, [prs, cachedPrs]);

  if (!merged.length) return null;
  const visible =
    showAll || merged.length <= MAX_COLLAPSED
      ? merged
      : merged.slice(0, MAX_COLLAPSED);

  return (
    <section aria-label="Pull requests">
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
        <span>Pull requests</span>
        <span className="agent-overview__badge">{merged.length}</span>
      </button>
      {!collapsed ? (
        <>
          <div className="overview-pr__list">
            {visible.map((pr) => {
              const displayLabel = pr.title
                ? `#${pr.number} ${pr.title}`
                : `${pr.repo}#${pr.number}`;
              const showCard = (el: HTMLElement) => {
                const pos = clampHoverPos(el.getBoundingClientRect());
                setHovered({ pr, ...pos });
              };
              return (
                <div
                  key={pr.url}
                  className="overview-pr__row"
                  onMouseEnter={(e) => showCard(e.currentTarget)}
                  onMouseLeave={() => setHovered(null)}
                  onFocus={(e) => showCard(e.currentTarget)}
                  onBlur={() => setHovered(null)}
                >
                  <button
                    type="button"
                    className="overview-pr__btn"
                    aria-label={`Open PR ${displayLabel}`}
                    onClick={() =>
                      finish(() => openPaneBrowser(pr.url, chatId))
                    }
                  >
                    <PrStateIcon state={pr.state} />
                    <span className="overview-pr__label">{displayLabel}</span>
                  </button>
                  <button
                    type="button"
                    className="overview-pr__ext"
                    aria-label={`Open #${pr.number} in external browser`}
                    title="Open in system browser"
                    onClick={() =>
                      window.open(pr.url, "_blank", "noopener,noreferrer")
                    }
                  >
                    <SquareArrowOutUpRight size={12} aria-hidden="true" />
                  </button>
                </div>
              );
            })}
          </div>
          {merged.length > MAX_COLLAPSED ? (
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
      {hovered ? (
        <div
          className="overview-hover-card"
          role="tooltip"
          style={{ left: hovered.left, top: hovered.top }}
        >
          <div className="overview-pr-card__top">
            <PrStateIcon state={hovered.pr.state} />
            <span>
              {hovered.pr.repo}#{hovered.pr.number}
            </span>
            <span
              className="overview-pr-card__pill"
              data-state={hovered.pr.state}
            >
              {hovered.pr.state}
            </span>
          </div>
          <strong className="overview-pr-card__title">
            {hovered.pr.title ?? `Pull request #${hovered.pr.number}`}
          </strong>
          <div className="overview-pr-card__meta">
            {hovered.pr.headRef || hovered.pr.baseRef ? (
              <span>
                Branch:{" "}
                <code>
                  {hovered.pr.headRef ?? "?"} → {hovered.pr.baseRef ?? "?"}
                </code>
              </span>
            ) : null}
            {hovered.pr.author ? (
              <span>Author: @{hovered.pr.author}</span>
            ) : null}
          </div>
          {hovered.pr.bodyPreview ? (
            <div className="overview-pr-card__body">
              {hovered.pr.bodyPreview}
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
