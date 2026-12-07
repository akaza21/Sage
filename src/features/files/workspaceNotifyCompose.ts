import { isShortId, safeOrdinal } from "../../domain/guards";
import { parentResource } from "../../domain/resourceIdentity";
import type { ResourceRef } from "../../domain/workbench";
import type {
  LiveProjectNotifyStamp,
  WorkspaceNotifyHooks,
  WorkspaceNotifyNotice,
} from "../../domain/workspaceNotify";

import { createNotifyRefreshes } from "./workspaceNotifyRefreshes";
import {
  clearWorkspaceNotifySubscribersForTests,
  getNotifyListingAdmissionState,
  MAX_IN_FLIGHT_NOTIFY_INVALIDATIONS,
  MAX_NOTIFY_LISTING_WAITERS,
  MAX_NOTIFY_SEARCH_SUBSCRIBERS,
  publishWorkspaceNotifySearch,
  resetNotifyListingAdmission,
  resetNotifyListingAdmissionForTests,
} from "../../shared/state/workspaceNotifyBus";

export {
  getNotifyListingAdmissionState,
  MAX_NOTIFY_LISTING_WAITERS,
  MAX_NOTIFY_SEARCH_SUBSCRIBERS,
  resetNotifyListingAdmission,
};

export const WORKSPACE_NOTIFY_EVENT = "workspace-notify-v2";

export function isIgnoreRuleFile(relativePath: string): boolean {
  return /(?:^|\/)\.(?:git)?ignore$/i.test(relativePath);
}

export function workspaceNotifyBatchNotices(value: unknown): unknown[] {
  const notices = (value as { notices?: unknown } | null)?.notices;
  return Array.isArray(notices) &&
    notices.length <= MAX_NOTIFY_BATCH_NOTICES &&
    Object.keys(value as object).length === 1
    ? notices
    : [];
}

/**
 * The native watcher sends at most this many notices in one event; equal to
 * `MAX_BATCH_NOTICES` in `src-tauri/src/workspace_notify/batch.rs`.
 */
export const MAX_NOTIFY_BATCH_NOTICES = 256;

const NOTICE_KEYS = [
  "projectId",
  "projectGeneration",
  "transitionEpoch",
  "rootId",
  "relativePath",
  "kind",
] as const;

interface BoundNotifySession {
  live: LiveProjectNotifyStamp;
  unlisten: () => void;
}

let session: BoundNotifySession | null = null;

const MAX_NOTICE_PATH_BYTES = 16 * 1024;
/**
 * `ignored`: something changed inside the ignored folder the notice names
 * (the topmost one; the watcher folds everything below it into this).
 */
const NOTICE_KINDS = new Set([
  "created",
  "changed",
  "deleted",
  "resync",
  "ignored",
  "repository",
]);

function boundedNotifyPath(value: unknown): value is string {
  if (typeof value !== "string" || value.length === 0 || value.includes("\0")) {
    return false;
  }
  return (
    utf8ByteLength(value) <= MAX_NOTICE_PATH_BYTES &&
    !value.includes("\\") &&
    !value.startsWith("/") &&
    !value.endsWith("/") &&
    value
      .split("/")
      .every((segment) => segment !== "" && segment !== "." && segment !== "..")
  );
}

function boundedNotifyKind(value: unknown): value is string {
  return typeof value === "string" && NOTICE_KINDS.has(value);
}

export function acceptWorkspaceNotifyNotice(
  value: unknown,
  live: LiveProjectNotifyStamp,
): WorkspaceNotifyNotice | null {
  if (!value || typeof value !== "object") {
    return null;
  }
  const record = value as Record<string, unknown>;
  const keys = Object.keys(record);
  if (
    keys.length !== NOTICE_KEYS.length + ("gitRelevant" in record ? 1 : 0) ||
    NOTICE_KEYS.some((key) => !keys.includes(key))
  ) {
    return null;
  }
  const projectGeneration = safeOrdinal(record.projectGeneration);
  const transitionEpoch = safeOrdinal(record.transitionEpoch);
  if (
    !isShortId(record.projectId) ||
    projectGeneration === null ||
    transitionEpoch === null ||
    !isShortId(record.rootId) ||
    !boundedNotifyPath(record.relativePath) ||
    !boundedNotifyKind(record.kind) ||
    ("gitRelevant" in record && typeof record.gitRelevant !== "boolean")
  ) {
    return null;
  }
  if (
    record.projectId !== live.projectId ||
    projectGeneration !== live.projectGeneration ||
    transitionEpoch !== live.transitionEpoch ||
    !live.roots.some((root) => root.rootId === record.rootId)
  ) {
    return null;
  }
  return {
    projectId: record.projectId,
    projectGeneration,
    transitionEpoch,
    rootId: record.rootId,
    relativePath: record.relativePath,
    kind: record.kind,
    ...(typeof record.gitRelevant === "boolean"
      ? { gitRelevant: record.gitRelevant }
      : {}),
  };
}

export function listingResourceForNotify(
  notice: WorkspaceNotifyNotice,
): ResourceRef {
  if (notice.kind === "resync") {
    return { rootId: notice.rootId, relativePath: "" };
  }
  if (notice.kind === "ignored") {
    return { rootId: notice.rootId, relativePath: notice.relativePath };
  }
  return parentResource({
    rootId: notice.rootId,
    relativePath: notice.relativePath,
  });
}

export function resetWorkspaceNotifyComposeForTests(): void {
  clearWorkspaceNotifySubscribersForTests();
  resetNotifyListingAdmissionForTests();
}

function sameLiveStamp(
  left: LiveProjectNotifyStamp,
  right: LiveProjectNotifyStamp,
): boolean {
  return (
    left.projectId === right.projectId &&
    left.roots.length === right.roots.length &&
    left.roots.every(
      (root, index) => root.rootId === right.roots[index]?.rootId,
    )
  );
}

async function dropSession(
  hooks: Pick<WorkspaceNotifyHooks, "unwatch">,
): Promise<void> {
  if (!session) {
    return;
  }
  const projectId = session.live.projectId;
  session.unlisten();
  session = null;
  resetNotifyListingAdmission();
  try {
    await hooks.unwatch({ projectId });
  } catch {
    /* fail-closed: the live Project is already gone */
  }
}

export async function syncLiveProjectWorkspaceNotify(
  live: LiveProjectNotifyStamp | null,
  hooks: WorkspaceNotifyHooks,
): Promise<void> {
  if (!live) {
    await dropSession(hooks);
    return;
  }
  if (session && sameLiveStamp(session.live, live)) {
    return;
  }
  if (session && session.live.projectId !== live.projectId) {
    await dropSession(hooks);
  } else if (session) {
    session.unlisten();
    session = null;
  }
  let bound: BoundNotifySession | null = null;
  const refreshes = createNotifyRefreshes(
    hooks.invalidate,
    () => bound !== null && session === bound,
    MAX_IN_FLIGHT_NOTIFY_INVALIDATIONS,
    publishWorkspaceNotifySearch,
  );
  const unlisten = await hooks.listen((value) => {
    if (!session) {
      return;
    }
    const accepted = acceptWorkspaceNotifyNotice(value, session.live);
    if (!accepted) {
      return;
    }
    if (accepted.kind === "repository") {
      publishWorkspaceNotifySearch(accepted);
      return;
    }
    if (accepted.kind === "ignored") {
      refreshes.ignoredFolder(accepted);
      return;
    }
    publishWorkspaceNotifySearch(accepted);
    const listing = listingResourceForNotify(accepted);
    // A rule-file change refreshes the whole root, so it must not be
    // coalesced into a refresh of its folder that is already running.
    if (accepted.kind === "resync" || isIgnoreRuleFile(accepted.relativePath)) {
      void Promise.resolve(hooks.invalidate(accepted, listing));
      return;
    }
    refreshes.folder({ notice: accepted, listing });
  });
  bound = {
    live,
    unlisten() {
      unlisten();
      refreshes.dispose();
      hooks.dispose?.();
    },
  };
  session = bound;
  try {
    await hooks.watch({
      stamp: {
        projectId: live.projectId,
        projectGeneration: live.projectGeneration,
        transitionEpoch: live.transitionEpoch,
      },
      roots: live.roots,
    });
  } catch {
    await dropSession(hooks);
  }
}
import { utf8ByteLength } from "../../domain/text";
