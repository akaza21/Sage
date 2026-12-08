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

const MAX_COLLAPSED = 4;
const PR_URL_RE =
  /^https?:\/\/(?:www\.)?github\.com\/([A-Za-z0-9._-]+\/[A-Za-z0-9._-]+)\/pull\/(\d+)(?:\/.*|[?#].*)?$/i;

function normalizePrUrl(raw: string): string | null {
  const m = PR_URL_RE.exec(raw.trim());
  return m
    ? `https://github.com/${m[1]!.toLowerCase()}/pull/${Number(m[2])}`
    : null;
}

function parseFallbackPr(pr: TaskPullRequest): ChatPullRequest | null {
  const m = PR_URL_RE.exec(pr.url.trim());
  if (!m) return null;
  const repo = m[1]!.toLowerCase();
  const number = Number(m[2]);
  return {
    number,
    repo,
    url: `https://github.com/${repo}/pull/${number}`,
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
    chatId: string;
    pr: ChatPullRequest;
    left: number;
    top: number;
  } | null>(null);

  const [cachedState, setCachedState] = useState<{
    chatId: string;
    list: readonly ChatPullRequest[] | undefined;
  }>({ chatId: "", list: undefined });

  const urlListKey = useMemo(
    () =>
      prs
        .map((p) => normalizePrUrl(p.url))
        .filter((u): u is string => u !== null)
        .join("\n"),
    [prs],
  );

  useEffect(() => {
    if (!chatId || !urlListKey) return;
    const urls = urlListKey.split("\n");
    let live = true;
    let unsub: (() => void) | undefined;
    void import("../../shared/state/overviewStore")
      .then(({ useOverviewStore }) => {
        if (!live) return;
        setCachedState({
          chatId,
          list: useOverviewStore.getState().prsByChat[chatId],
        });
        unsub = useOverviewStore.subscribe((s) => {
          if (live) setCachedState({ chatId, list: s.prsByChat[chatId] });
        });
        void useOverviewStore.getState().refreshChatPullRequests(chatId, urls);
      })
      .catch(() => undefined);
    return () => {
      live = false;
      unsub?.();
    };
  }, [chatId, urlListKey]);

  const cachedPrs =
    cachedState.chatId === chatId ? cachedState.list : undefined;
  const activeHovered = hovered?.chatId === chatId ? hovered : null;

  const merged = useMemo<readonly ChatPullRequest[]>(() => {
    const byUrl = new Map<string, ChatPullRequest>();
    for (const item of cachedPrs ?? []) {
      const key = normalizePrUrl(item.url);
      if (key) byUrl.set(key, item);
    }
    const out: ChatPullRequest[] = [];
    const seen = new Set<string>();
    for (const item of prs) {
      const key = normalizePrUrl(item.url);
      if (!key || seen.has(key)) continue;
      seen.add(key);
      const resolved = byUrl.get(key) ?? parseFallbackPr(item);
      if (resolved) out.push(resolved);
    }
    for (const item of cachedPrs ?? []) {
      const key = normalizePrUrl(item.url);
      if (!key || seen.has(key)) continue;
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
                setHovered({ chatId, pr, ...pos });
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
      {activeHovered ? (
        <div
          className="overview-hover-card"
          role="tooltip"
          style={{ left: activeHovered.left, top: activeHovered.top }}
        >
          <div className="overview-pr-card__top">
            <PrStateIcon state={activeHovered.pr.state} />
            <span>
              {activeHovered.pr.repo}#{activeHovered.pr.number}
            </span>
            <span
              className="overview-pr-card__pill"
              data-state={activeHovered.pr.state}
            >
              {activeHovered.pr.state}
            </span>
          </div>
          <strong className="overview-pr-card__title">
            {activeHovered.pr.title ??
              `Pull request #${activeHovered.pr.number}`}
          </strong>
          <div className="overview-pr-card__meta">
            {activeHovered.pr.headRef || activeHovered.pr.baseRef ? (
              <span>
                Branch:{" "}
                <code>
                  {activeHovered.pr.headRef ?? "?"} →{" "}
                  {activeHovered.pr.baseRef ?? "?"}
                </code>
              </span>
            ) : null}
            {activeHovered.pr.author ? (
              <span>Author: @{activeHovered.pr.author}</span>
            ) : null}
          </div>
          {activeHovered.pr.bodyPreview ? (
            <div className="overview-pr-card__body">
              {activeHovered.pr.bodyPreview}
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
