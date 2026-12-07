import { afterEach, describe, expect, it, vi } from "vitest";

import {
  childResource,
  parentResource,
} from "../../../domain/resourceIdentity";
import {
  isIgnoreRuleFile,
  type LiveProjectNotifyStamp,
  type WorkspaceNotifyNotice,
} from "../../../domain/workspaceNotify";
import {
  MAX_IN_FLIGHT_NOTIFY_INVALIDATIONS,
  acquireNotifyListingSlot,
  publishWorkspaceNotifySearch,
  releaseNotifyListingSlot,
  subscribeWorkspaceNotifyRepository,
  subscribeWorkspaceNotifySearch,
} from "../../../shared/state/workspaceNotifyBus";
import {
  MAX_NOTIFY_BATCH_NOTICES,
  MAX_NOTIFY_LISTING_WAITERS,
  MAX_NOTIFY_SEARCH_SUBSCRIBERS,
  acceptWorkspaceNotifyNotice,
  listingResourceForNotify,
  resetNotifyListingAdmission,
  resetWorkspaceNotifyComposeForTests,
  syncLiveProjectWorkspaceNotify,
  workspaceNotifyBatchNotices,
} from "./workspaceNotifyCompose";
import type { ResourceRef } from "../../../domain/workbench";

const live: LiveProjectNotifyStamp = {
  projectId: "project-a",
  projectGeneration: 3,
  transitionEpoch: 7,
  roots: [{ rootId: "root-a" }],
};

const notice: WorkspaceNotifyNotice = {
  projectId: "project-a",
  projectGeneration: 3,
  transitionEpoch: 7,
  rootId: "root-a",
  relativePath: "src/main.ts",
  kind: "changed",
};

describe("workspace notify compose", () => {
  afterEach(async () => {
    resetWorkspaceNotifyComposeForTests();
    await syncLiveProjectWorkspaceNotify(null, {
      watch: vi.fn(),
      unwatch: vi.fn(),
      listen: vi.fn(async () => () => undefined),
      invalidate: vi.fn(),
    });
  });

  it("accepts a notice that matches the live Project stamp", () => {
    expect(acceptWorkspaceNotifyNotice(notice, live)).toEqual(notice);
  });

  it("accepts native Git relevance only as an optional boolean", () => {
    const output = { ...notice, gitRelevant: false };
    expect(acceptWorkspaceNotifyNotice(output, live)).toEqual(output);
    expect(
      acceptWorkspaceNotifyNotice({ ...notice, gitRelevant: "false" }, live),
    ).toBeNull();
  });

  it("accepts a resync notice and maps it to the root listing", () => {
    const resync = { ...notice, relativePath: "lost-notices", kind: "resync" };
    expect(acceptWorkspaceNotifyNotice(resync, live)).toEqual(resync);
    expect(listingResourceForNotify(resync)).toEqual(childResource("root-a"));
  });

  it("delivers listing/search immediately and routes the later Git decision only to repositories", async () => {
    const searches: WorkspaceNotifyNotice[] = [];
    const repositories: WorkspaceNotifyNotice[] = [];
    const listings: ResourceRef[] = [];
    let emit: (value: unknown) => void = () => undefined;
    const stopSearch = subscribeWorkspaceNotifySearch((value) =>
      searches.push(value),
    );
    const stopRepository = subscribeWorkspaceNotifyRepository((value) =>
      repositories.push(value),
    );
    await syncLiveProjectWorkspaceNotify(live, {
      watch: async () => ({ generation: 1 }),
      unwatch: async () => undefined,
      listen: async (listener) => {
        emit = listener;
        return () => undefined;
      },
      invalidate: (_notice, listing) => {
        listings.push(listing);
      },
    });
    const listing = { ...notice, gitRelevant: false };
    emit(listing);
    expect(searches).toEqual([listing]);
    expect(listings).toEqual([childResource("root-a", "src")]);
    expect(repositories).toEqual([]);

    const decision = { ...notice, kind: "repository" };
    emit(decision);
    expect(repositories).toEqual([decision]);
    expect(searches).toEqual([listing]);
    expect(listings).toHaveLength(1);
    emit({ ...decision, transitionEpoch: 6 });
    expect(repositories).toHaveLength(1);
    stopSearch();
    stopRepository();
  });

  it("rejects a notice whose path or kind is outside the native bounds", () => {
    const oversize = "a".repeat(16 * 1024 + 1);
    expect(
      acceptWorkspaceNotifyNotice(
        { ...notice, relativePath: "src/../x.ts" },
        live,
      ),
    ).toBeNull();
    expect(
      acceptWorkspaceNotifyNotice(
        { ...notice, relativePath: "src\\main.ts" },
        live,
      ),
    ).toBeNull();
    expect(
      acceptWorkspaceNotifyNotice(
        { ...notice, relativePath: "/src/main.ts" },
        live,
      ),
    ).toBeNull();
    expect(
      acceptWorkspaceNotifyNotice({ ...notice, relativePath: "src/" }, live),
    ).toBeNull();
    expect(
      acceptWorkspaceNotifyNotice({ ...notice, relativePath: oversize }, live),
    ).toBeNull();
    expect(
      acceptWorkspaceNotifyNotice({ ...notice, kind: "renamed" }, live),
    ).toBeNull();
  });

  it("ignores a stale projectGeneration or transitionEpoch", () => {
    expect(
      acceptWorkspaceNotifyNotice({ ...notice, projectGeneration: 4 }, live),
    ).toBeNull();
    expect(
      acceptWorkspaceNotifyNotice({ ...notice, transitionEpoch: 8 }, live),
    ).toBeNull();
    expect(
      acceptWorkspaceNotifyNotice({ ...notice, projectId: "project-b" }, live),
    ).toBeNull();
  });

  it("maps the changed path to its parent listing resource", () => {
    expect(listingResourceForNotify(notice)).toEqual(
      parentResource({ rootId: "root-a", relativePath: "src/main.ts" }),
    );
    expect(
      listingResourceForNotify({ ...notice, relativePath: "notes.md" }),
    ).toEqual(childResource("root-a"));
  });

  it("watches the live Project and invalidates only accepted notices", async () => {
    const watch = vi.fn().mockResolvedValue({ generation: 2 });
    const unwatch = vi.fn().mockResolvedValue(undefined);
    let emit: (value: WorkspaceNotifyNotice) => void = () => undefined;
    const listen = vi.fn(async (next: typeof emit) => {
      emit = next;
      return () => undefined;
    });
    const invalidate = vi.fn();

    await syncLiveProjectWorkspaceNotify(live, {
      watch,
      unwatch,
      listen,
      invalidate,
    });

    expect(watch).toHaveBeenCalledWith({
      stamp: {
        projectId: "project-a",
        projectGeneration: 3,
        transitionEpoch: 7,
      },
      roots: [{ rootId: "root-a" }],
    });

    emit(notice);
    emit({ ...notice, projectGeneration: 9 });
    expect(invalidate).toHaveBeenCalledTimes(1);
    expect(invalidate).toHaveBeenCalledWith(
      notice,
      parentResource({ rootId: "root-a", relativePath: "src/main.ts" }),
    );
  });

  it("unwatches the previous Project when the live Project is cleared", async () => {
    const watch = vi.fn().mockResolvedValue({ generation: 1 });
    const unwatch = vi.fn().mockResolvedValue(undefined);
    const listen = vi.fn(async () => () => undefined);

    await syncLiveProjectWorkspaceNotify(live, {
      watch,
      unwatch,
      listen,
      invalidate: vi.fn(),
    });
    await syncLiveProjectWorkspaceNotify(null, {
      watch,
      unwatch,
      listen,
      invalidate: vi.fn(),
    });

    expect(unwatch).toHaveBeenCalledWith({ projectId: "project-a" });
  });

  it("listens before watch so queued notices are not dropped", async () => {
    const order: string[] = [];
    const invalidate = vi.fn();
    let emit: (value: WorkspaceNotifyNotice) => void = () => undefined;
    await syncLiveProjectWorkspaceNotify(live, {
      async watch() {
        order.push("watch");
        emit(notice);
        return { generation: 1 };
      },
      unwatch: vi.fn(),
      async listen(next) {
        order.push("listen");
        emit = next;
        return () => undefined;
      },
      invalidate,
    });
    expect(order).toEqual(["listen", "watch"]);
    expect(invalidate).toHaveBeenCalledTimes(1);
  });

  it("refreshes a folder once more when notices arrive during its refresh", async () => {
    let emit: (value: WorkspaceNotifyNotice) => void = () => undefined;
    const finishers: Array<() => void> = [];
    const invalidate = vi.fn(
      (_notice: WorkspaceNotifyNotice) =>
        new Promise<void>((resolve) => {
          finishers.push(resolve);
        }),
    );
    await syncLiveProjectWorkspaceNotify(live, {
      watch: vi.fn().mockResolvedValue({ generation: 1 }),
      unwatch: vi.fn(),
      async listen(next) {
        emit = next;
        return () => undefined;
      },
      invalidate,
    });
    emit(notice);
    emit({ ...notice, relativePath: "src/other.ts" });
    emit({ ...notice, relativePath: "src/third.ts" });
    expect(invalidate).toHaveBeenCalledTimes(1);
    finishers[0]();
    await vi.waitFor(() => expect(invalidate).toHaveBeenCalledTimes(2));
    expect(invalidate.mock.calls[1][0]).toMatchObject({
      relativePath: "src/third.ts",
    });
    finishers[1]();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(invalidate).toHaveBeenCalledTimes(2);
  });

  it("never coalesces an ignore-file change into a running folder refresh", async () => {
    let emit: (value: WorkspaceNotifyNotice) => void = () => undefined;
    const invalidate = vi.fn(
      (_notice: WorkspaceNotifyNotice) => new Promise<void>(() => undefined),
    );
    await syncLiveProjectWorkspaceNotify(live, {
      watch: vi.fn().mockResolvedValue({ generation: 1 }),
      unwatch: vi.fn(),
      async listen(next) {
        emit = next;
        return () => undefined;
      },
      invalidate,
    });
    emit({ ...notice, relativePath: "src/.gitignore~" });
    emit({ ...notice, relativePath: "src/.gitignore" });
    expect(invalidate).toHaveBeenCalledTimes(2);
    expect(invalidate.mock.calls[1][0]).toMatchObject({
      relativePath: "src/.gitignore",
    });
  });

  it("recognizes ignore files by name only", () => {
    for (const path of [".gitignore", "src/.ignore", "a/b/.GITIGNORE"]) {
      expect(isIgnoreRuleFile(path)).toBe(true);
    }
    for (const path of ["notes.gitignore.txt", ".gitignore.bak", "gitignore"]) {
      expect(isIgnoreRuleFile(path)).toBe(false);
    }
  });

  it("queues a ninth distinct folder refresh until a slot frees", async () => {
    expect(MAX_IN_FLIGHT_NOTIFY_INVALIDATIONS).toBe(8);
    let emit: (value: WorkspaceNotifyNotice) => void = () => undefined;
    const finishers: Array<() => void> = [];
    const invalidate = vi.fn(
      (_notice: WorkspaceNotifyNotice, _listing: ResourceRef) =>
        new Promise<void>((resolve) => {
          finishers.push(resolve);
        }),
    );
    await syncLiveProjectWorkspaceNotify(live, {
      watch: vi.fn().mockResolvedValue({ generation: 1 }),
      unwatch: vi.fn(),
      async listen(next) {
        emit = next;
        return () => undefined;
      },
      invalidate,
    });
    for (let index = 0; index < 9; index += 1) {
      emit({ ...notice, relativePath: `dir-${index}/file.ts` });
    }
    expect(invalidate).toHaveBeenCalledTimes(8);
    emit({ ...notice, relativePath: "lost-notices", kind: "resync" });
    expect(invalidate).toHaveBeenCalledTimes(9);
    expect(invalidate).toHaveBeenLastCalledWith(
      { ...notice, relativePath: "lost-notices", kind: "resync" },
      childResource("root-a"),
    );
    finishers[0]();
    await vi.waitFor(() => expect(invalidate).toHaveBeenCalledTimes(10));
    expect(invalidate).toHaveBeenLastCalledWith(
      { ...notice, relativePath: "dir-8/file.ts" },
      childResource("root-a", "dir-8"),
    );
  });

  it("stops throttled ignored-folder refreshes when the session ends", async () => {
    vi.useFakeTimers();
    let emit: (value: WorkspaceNotifyNotice) => void = () => undefined;
    const invalidate = vi.fn();
    const hooks = {
      watch: vi.fn().mockResolvedValue({ generation: 1 }),
      unwatch: vi.fn(),
      async listen(next: (value: unknown) => void) {
        emit = next;
        return () => undefined;
      },
      invalidate,
    };
    await syncLiveProjectWorkspaceNotify(live, hooks);
    const ignored = { ...notice, relativePath: "target", kind: "ignored" };
    emit(ignored);
    emit(ignored);
    await syncLiveProjectWorkspaceNotify(null, hooks);
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(invalidate).toHaveBeenCalledTimes(1);
    vi.useRealTimers();
  });

  it("reads the notices of a bounded native batch only", () => {
    expect(workspaceNotifyBatchNotices({ notices: [notice] })).toEqual([
      notice,
    ]);
    expect(workspaceNotifyBatchNotices(notice)).toEqual([]);
    expect(workspaceNotifyBatchNotices({ notices: [], extra: 1 })).toEqual([]);
    expect(
      workspaceNotifyBatchNotices({
        notices: Array.from(
          { length: MAX_NOTIFY_BATCH_NOTICES + 1 },
          () => notice,
        ),
      }),
    ).toEqual([]);
  });

  it("rejects a listing-slot wait beyond the cache-sized waiter cap", async () => {
    expect(MAX_NOTIFY_LISTING_WAITERS).toBe(64);
    const held = await Promise.all(
      Array.from({ length: MAX_IN_FLIGHT_NOTIFY_INVALIDATIONS }, () =>
        acquireNotifyListingSlot(),
      ),
    );
    expect(held.every(Boolean)).toBe(true);
    const waiting = Array.from({ length: MAX_NOTIFY_LISTING_WAITERS }, () =>
      acquireNotifyListingSlot(),
    );
    await Promise.resolve();
    await expect(acquireNotifyListingSlot()).resolves.toBe(false);
    resetNotifyListingAdmission();
    await Promise.all(waiting);
    for (
      let index = 0;
      index < MAX_IN_FLIGHT_NOTIFY_INVALIDATIONS;
      index += 1
    ) {
      releaseNotifyListingSlot();
    }
  });

  it("does not leak a listing slot when release wakes a waiter then reset runs", async () => {
    const held = await Promise.all(
      Array.from({ length: MAX_IN_FLIGHT_NOTIFY_INVALIDATIONS }, () =>
        acquireNotifyListingSlot(),
      ),
    );
    expect(held.every(Boolean)).toBe(true);
    let ninth: boolean | undefined;
    const ninthPending = acquireNotifyListingSlot().then((acquired) => {
      ninth = acquired;
      return acquired;
    });
    releaseNotifyListingSlot();
    resetNotifyListingAdmission();
    await expect(ninthPending).resolves.toBe(false);
    expect(ninth).toBe(false);
    await expect(acquireNotifyListingSlot()).resolves.toBe(true);
    for (
      let index = 0;
      index < MAX_IN_FLIGHT_NOTIFY_INVALIDATIONS;
      index += 1
    ) {
      releaseNotifyListingSlot();
    }
  });

  it("ignores a ninth Search subscriber", () => {
    expect(MAX_NOTIFY_SEARCH_SUBSCRIBERS).toBe(8);
    const heard: number[] = [];
    const unsubscribers: Array<() => void> = [];
    for (let index = 0; index < 9; index += 1) {
      const slot = index;
      unsubscribers.push(
        subscribeWorkspaceNotifySearch(() => {
          heard.push(slot);
        }),
      );
    }
    publishWorkspaceNotifySearch(notice);
    expect(heard).toEqual([0, 1, 2, 3, 4, 5, 6, 7]);
    for (const unsubscribe of unsubscribers) {
      unsubscribe();
    }
  });
});
