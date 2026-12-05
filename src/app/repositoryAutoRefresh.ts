// The poll backs off up to a cap that keeps an idle window's Git work near 0.5%
// of one core.

import type { WorkspaceNotifyNotice } from "../features/files/workspaceNotifyCompose";

export const REFRESH_DEBOUNCE_MS = 300;
/** Caps the debounce so a busy build cannot hold a refresh back. */
export const MAX_WAIT_MS = 1_500;
export const STAMP_INTERVAL_MS = 500;
/** With a watcher, Git's writes (commit, checkout, fetch, push, branch)
 * arrive as a `.git` notice that asks for the stamp within a tick; this slow
 * check covers what no notice reaches, such as a linked worktree's Git
 * folder outside the watched roots. An idle window no longer asks twice a
 * second. */
export const WATCHED_STAMP_INTERVAL_MS = 5_000;
export const MIN_POLL_MS = 2_000;
export const MAX_POLL_MS = 15_000;
export const MIN_IDLE_POLL_MS = 30_000;
export const MAX_IDLE_POLL_MS = 120_000;
/** How long Git is polled after the watcher's last lost-events resync. */
export const RESYNC_POLL_MS = 60_000;
const POLL_STATUS_FACTOR = 10;
const IDLE_STATUS_FACTOR = 200;
const MAX_BACKOFF_STEPS = 8;

/** `skipped`: the store was busy and refreshed nothing. */
export type RefreshOutcome = "changed" | "unchanged" | "skipped";

export interface RepositoryAutoRefreshDeps {
  refresh(): Promise<RefreshOutcome>;
  changeStamp(): Promise<string>;
  subscribeNotices(
    listener: (notice: WorkspaceNotifyNotice) => void,
  ): () => void;
  /** The watcher misses some edits from the start (see the hook). */
  pollAlways: boolean;
}

/** Git rewrites these by the hundred in a rebase; the stamp covers the rest. */
const isGitInternal = (path: string) => /(?:^|\/)\.git(?:\/|$)/i.test(path);

const clamp = (low: number, high: number, value: number) =>
  Math.min(high, Math.max(low, value));

export const pollDelay = (statusMs: number, idlePolls = 0) =>
  Math.min(
    clamp(MIN_IDLE_POLL_MS, MAX_IDLE_POLL_MS, statusMs * IDLE_STATUS_FACTOR),
    clamp(MIN_POLL_MS, MAX_POLL_MS, statusMs * POLL_STATUS_FACTOR) *
      2 ** idlePolls,
  );

export function startRepositoryAutoRefresh(
  deps: RepositoryAutoRefreshDeps,
): () => void {
  let stopped = false;
  let debounce: ReturnType<typeof setTimeout> | null = null;
  let stampTimer: ReturnType<typeof setTimeout> | null = null;
  let pollTimer: ReturnType<typeof setTimeout> | null = null;
  let refreshing = false;
  let rerun = false;
  let stampInFlight = false;
  let lastStamp: string | null = null;
  let gitStampSoon = false;
  let resyncPollUntil = -Infinity;
  const polling = () => deps.pollAlways || performance.now() < resyncPollUntil;
  let idlePolls = 0;
  let activity = false;
  let lastRefreshMs = 0;
  let askedAt: number | null = null;

  const visible = () =>
    !document.hidden && document.visibilityState === "visible";

  const clear = (timer: ReturnType<typeof setTimeout> | null) => {
    if (timer !== null) clearTimeout(timer);
    return null;
  };

  // A stamp change comes at most once a tick, so it need not settle first.
  const request = (settle = REFRESH_DEBOUNCE_MS, fromPoll = false) => {
    if (stopped || !visible()) return;
    if (!fromPoll) {
      activity = true;
      idlePolls = 0;
    }
    const now = performance.now();
    askedAt ??= now;
    debounce = clear(debounce);
    const wait = Math.min(settle, askedAt + MAX_WAIT_MS - now);
    debounce = setTimeout(() => void flush(), Math.max(0, wait));
  };

  const flush = async () => {
    debounce = null;
    if (refreshing) {
      rerun = true;
      return;
    }
    refreshing = true;
    askedAt = null;
    const pollOnly = !activity;
    activity = false;
    const started = performance.now();
    let outcome: RefreshOutcome = "changed";
    try {
      outcome = await deps.refresh();
    } catch {
      /* the store reports refresh errors */
    }
    lastRefreshMs = performance.now() - started;
    refreshing = false;
    if (stopped) return;
    if (outcome === "changed") idlePolls = 0;
    else if (outcome === "unchanged" && pollOnly && !activity) {
      idlePolls = Math.min(MAX_BACKOFF_STEPS, idlePolls + 1);
    }
    // A rename, commit or Project change kept it from running: retry soon.
    if (outcome === "skipped") {
      pollTimer = clear(pollTimer);
      if (visible()) {
        pollTimer = setTimeout(() => request(), STAMP_INTERVAL_MS);
      }
      return;
    }
    if (rerun) {
      rerun = false;
      request();
    }
    schedulePoll();
  };

  const schedulePoll = () => {
    pollTimer = clear(pollTimer);
    if (stopped || !polling() || !visible()) return;
    pollTimer = setTimeout(
      () => request(REFRESH_DEBOUNCE_MS, true),
      pollDelay(lastRefreshMs, idlePolls),
    );
  };

  const scheduleStamp = (delay: number) => {
    stampTimer = clear(stampTimer);
    stampTimer = setTimeout(() => void checkStamp(), delay);
  };

  const checkStamp = async () => {
    stampTimer = null;
    gitStampSoon = false;
    if (stopped || !visible()) return;
    if (!stampInFlight) {
      stampInFlight = true;
      try {
        const stamp = await deps.changeStamp();
        if (lastStamp !== null && stamp !== lastStamp) request(0);
        lastStamp = stamp;
      } catch {
        /* no Project, or it is changing: try again next tick */
      }
      stampInFlight = false;
    }
    if (!stopped && visible() && stampTimer === null) {
      // Git wrote while this read ran: read again within a tick. Back off to
      // the watched interval once idle polls prove the repo is quiet.
      scheduleStamp(
        gitStampSoon || (deps.pollAlways && idlePolls === 0)
          ? STAMP_INTERVAL_MS
          : WATCHED_STAMP_INTERVAL_MS,
      );
    }
  };

  const pause = () => {
    debounce = clear(debounce);
    stampTimer = clear(stampTimer);
    pollTimer = clear(pollTimer);
    rerun = false;
    askedAt = null;
  };

  const resume = () => {
    request();
    if (stampTimer === null) void checkStamp();
    schedulePoll();
  };

  const onVisibility = () => (visible() ? resume() : pause());
  const onFocus = () => {
    if (visible()) request();
  };
  const onPageHide = () => pause();
  const onPageShow = () => {
    if (visible()) resume();
  };

  const stopNotices = deps.subscribeNotices((notice) => {
    // The watcher lost events: poll a while in case the burst is still going.
    if (notice.kind === "resync") {
      const wasPolling = polling();
      resyncPollUntil = performance.now() + RESYNC_POLL_MS;
      if (!wasPolling) schedulePoll();
    }
    if (!isGitInternal(notice.relativePath)) request();
    // Git wrote under `.git`: read the stamp soon, at most once a tick
    // through a rebase's hundreds of writes.
    else if (!gitStampSoon && visible()) {
      gitStampSoon = true;
      if (stampTimer !== null) scheduleStamp(STAMP_INTERVAL_MS);
    }
  });
  document.addEventListener("visibilitychange", onVisibility);
  window.addEventListener("focus", onFocus);
  window.addEventListener("pagehide", onPageHide);
  window.addEventListener("pageshow", onPageShow);
  if (visible()) {
    void checkStamp();
    schedulePoll();
  }

  return () => {
    stopped = true;
    pause();
    stopNotices();
    document.removeEventListener("visibilitychange", onVisibility);
    window.removeEventListener("focus", onFocus);
    window.removeEventListener("pagehide", onPageHide);
    window.removeEventListener("pageshow", onPageShow);
  };
}
