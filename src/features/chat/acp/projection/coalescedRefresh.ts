export const REFRESH_DEBOUNCE_MS = 50;
export const PROJECTION_CHANGE_DEBOUNCE_MS = 100;
export const PROJECTION_CHANGE_MAX_WAIT_MS = 250;

export interface ScheduleRefreshOptions {
  delayMs?: number;
  trailing?: boolean;
  maxWaitMs?: number;
}

export interface CoalescedRefresh {
  now(): void;
  schedule(beforeLoad?: () => void, options?: ScheduleRefreshOptions): void;
  dispose(): void;
}

// No client-side timeout: a hung read keeps holding its native page-read lease,
// so freeing the slot here would only turn the stall into capacity errors.
export interface CoalescedRefreshOptions {
  // A throw can start from the debounce timer or a rerun, where no caller would
  // see it.
  onThrow: (error: unknown) => void;
  maxInFlight?: number;
}

// A request may overtake a hung load (the caller discards the older answer);
// a rerun always follows the newest load.
export function coalescedRefresh(
  load: () => Promise<unknown>,
  { onThrow, maxInFlight = 1 }: CoalescedRefreshOptions,
): CoalescedRefresh {
  let disposed = false;
  let inFlight = 0;
  let newest = 0;
  let rerun = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let firstScheduledAt: number | null = null;

  const now = () => {
    if (disposed) return;
    if (inFlight >= maxInFlight) {
      rerun = true;
      return;
    }
    inFlight += 1;
    const id = ++newest;
    const settle = () => {
      inFlight -= 1;
      if (rerun && id === newest) {
        rerun = false;
        now();
      }
    };
    let pending: Promise<unknown>;
    try {
      pending = load();
    } catch (error) {
      settle();
      onThrow(error);
      return;
    }
    void pending.then(settle, settle);
  };

  return {
    now,
    schedule(beforeLoad, options) {
      if (disposed) return;
      const delayMs = options?.delayMs ?? REFRESH_DEBOUNCE_MS;
      const trailing = options?.trailing === true;
      const nowMs = Date.now();
      if (timer) {
        if (!trailing) return;
        const maxWait = options?.maxWaitMs;
        const remaining =
          maxWait !== undefined && firstScheduledAt !== null
            ? Math.max(0, firstScheduledAt + maxWait - nowMs)
            : delayMs;
        if (remaining <= 0) return;
        clearTimeout(timer);
        timer = setTimeout(
          () => {
            timer = null;
            firstScheduledAt = null;
            if (disposed) return;
            beforeLoad?.();
            now();
          },
          Math.min(delayMs, remaining),
        );
        return;
      }
      firstScheduledAt = nowMs;
      timer = setTimeout(() => {
        timer = null;
        firstScheduledAt = null;
        if (disposed) return;
        beforeLoad?.();
        now();
      }, delayMs);
    },
    dispose() {
      disposed = true;
      if (timer) clearTimeout(timer);
      timer = null;
      firstScheduledAt = null;
    },
  };
}
