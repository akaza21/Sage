import type { WorkspaceNotifyNotice } from "../../domain/workspaceNotify";

type NoticeListener = (notice: WorkspaceNotifyNotice) => void;
export const MAX_NOTIFY_SEARCH_SUBSCRIBERS = 8;
const searchSubscribers = new Set<NoticeListener>();
const repositorySubscribers = new Set<NoticeListener>();

function subscribeBounded(set: Set<NoticeListener>, fn: NoticeListener) {
  if (set.size >= MAX_NOTIFY_SEARCH_SUBSCRIBERS) return () => undefined;
  set.add(fn);
  return () => {
    set.delete(fn);
  };
}

export const subscribeWorkspaceNotifySearch = (fn: NoticeListener) =>
  subscribeBounded(searchSubscribers, fn);

export const subscribeWorkspaceNotifyRepository = (fn: NoticeListener) =>
  subscribeBounded(repositorySubscribers, fn);

export function publishWorkspaceNotifySearch(n: WorkspaceNotifyNotice): void {
  if (n.gitRelevant !== false) for (const fn of repositorySubscribers) fn(n);
  if (n.kind !== "repository") for (const fn of searchSubscribers) fn(n);
}

export const MAX_IN_FLIGHT_NOTIFY_INVALIDATIONS = 8;
export const MAX_NOTIFY_LISTING_WAITERS = 64;
let inFlight = 0;
let epoch = 0;
const waiters: Array<() => void> = [];

export const getNotifyListingAdmissionState = () => ({
  inFlight,
  waiting: waiters.length,
});

export async function acquireNotifyListingSlot(): Promise<boolean> {
  const start = epoch;
  if (inFlight < MAX_IN_FLIGHT_NOTIFY_INVALIDATIONS) {
    inFlight += 1;
    return start === epoch;
  }
  if (waiters.length >= MAX_NOTIFY_LISTING_WAITERS) return false;
  await new Promise<void>((resolve) => waiters.push(resolve));
  if (start !== epoch || inFlight >= MAX_IN_FLIGHT_NOTIFY_INVALIDATIONS)
    return false;
  inFlight += 1;
  return true;
}

export function releaseNotifyListingSlot(): void {
  inFlight = Math.max(0, inFlight - 1);
  waiters.shift()?.();
}

export function resetNotifyListingAdmission(): void {
  epoch += 1;
  for (const resolve of waiters.splice(0)) resolve();
}

export function resetNotifyListingAdmissionForTests(): void {
  clearWorkspaceNotifySubscribersForTests();
  resetNotifyListingAdmission();
  inFlight = 0;
}

export function clearWorkspaceNotifySubscribersForTests(): void {
  searchSubscribers.clear();
  repositorySubscribers.clear();
}
