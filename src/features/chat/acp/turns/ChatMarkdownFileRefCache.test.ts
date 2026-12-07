import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { acpDesktop } from "../../../../services/acpDesktop";
import type { WorkspaceNotifyNotice } from "../../../../domain/workspaceNotify";
import { publishWorkspaceNotifySearch } from "../../../../shared/state/workspaceNotifyBus";
import { resetWorkspaceNotifyComposeForTests } from "../../../files/explorer/workspaceNotifyCompose";
import {
  clearChatFileRefCache,
  NEGATIVE_CHAT_FILE_REF_TTL_MS,
  peekChatFileRefCache,
  resolveChatFileRefCached,
  type ResolvedChatFileRef,
} from "./ChatMarkdownFileRefCache";

function ref(
  rootId: string,
  relativePath: string,
  lineNumber: number | null = null,
): ResolvedChatFileRef {
  return {
    resource: { rootId, relativePath },
    lineNumber,
  };
}

function notice(
  overrides: Partial<WorkspaceNotifyNotice> & {
    kind: WorkspaceNotifyNotice["kind"];
  },
): WorkspaceNotifyNotice {
  return {
    projectId: "proj-1",
    projectGeneration: 1,
    transitionEpoch: 1,
    rootId: "root-1",
    relativePath: "src/app.ts",
    ...overrides,
  };
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-01-01T00:00:00.000Z"));
  clearChatFileRefCache();
  resetWorkspaceNotifyComposeForTests();
});

afterEach(() => {
  clearChatFileRefCache();
  resetWorkspaceNotifyComposeForTests();
  vi.useRealTimers();
});

describe("ChatMarkdownFileRefCache", () => {
  it("expires null entries after NEGATIVE_CHAT_FILE_REF_TTL_MS without extending cachedAt on read", async () => {
    const existing = ref("root-1", "src/existing.ts");
    const spy = vi
      .spyOn(acpDesktop, "resolveChatFileReference")
      .mockImplementation(async (_projectId, dest) =>
        dest === "src/existing.ts" ? existing : null,
      );

    expect(
      await resolveChatFileRefCached("proj-1", "root-1", "src/missing.ts"),
    ).toBeNull();
    expect(
      await resolveChatFileRefCached("proj-1", "root-1", "src/existing.ts"),
    ).toEqual(existing);
    expect(spy).toHaveBeenCalledTimes(2);

    vi.advanceTimersByTime(NEGATIVE_CHAT_FILE_REF_TTL_MS - 1);
    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/missing.ts"),
    ).toBeNull();
    expect(
      await resolveChatFileRefCached("proj-1", "root-1", "src/missing.ts"),
    ).toBeNull();
    expect(spy).toHaveBeenCalledTimes(2);

    vi.advanceTimersByTime(1);
    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/missing.ts"),
    ).toBeUndefined();
    expect(peekChatFileRefCache("proj-1", "root-1", "src/existing.ts")).toEqual(
      existing,
    );

    const created = ref("root-1", "src/missing.ts");
    spy.mockResolvedValueOnce(created);
    expect(
      await resolveChatFileRefCached("proj-1", "root-1", "src/missing.ts"),
    ).toEqual(created);
    expect(spy).toHaveBeenCalledTimes(3);
  });

  it("evicts null entries for the target project on created notice through workspace notify", async () => {
    const existing = ref("root-1", "src/existing.ts");
    const spy = vi
      .spyOn(acpDesktop, "resolveChatFileReference")
      .mockImplementation(async (_projectId, dest) =>
        dest === "src/existing.ts" ? existing : null,
      );

    await resolveChatFileRefCached("proj-1", "root-1", "src/new.ts");
    await resolveChatFileRefCached("proj-1", "root-1", "src/existing.ts");
    await resolveChatFileRefCached("proj-2", "root-2", "src/new.ts");
    expect(spy).toHaveBeenCalledTimes(3);

    publishWorkspaceNotifySearch(
      notice({
        projectId: "proj-1",
        rootId: "root-1",
        relativePath: "src/new.ts",
        kind: "created",
      }),
    );

    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/new.ts"),
    ).toBeUndefined();
    expect(peekChatFileRefCache("proj-1", "root-1", "src/existing.ts")).toEqual(
      existing,
    );
    expect(peekChatFileRefCache("proj-2", "root-2", "src/new.ts")).toBeNull();
  });

  it("evicts matching positive entries and descendants on deleted notice without evicting siblings or other roots", async () => {
    const exact = ref("root-1", "src/dir");
    const child = ref("root-1", "src/dir/nested/file.ts");
    const siblingPrefix = ref("root-1", "src/dir-other.ts");
    const otherRoot = ref("root-2", "src/dir/nested/file.ts");
    const otherProject = ref("root-1", "src/dir/nested/file.ts");

    vi.spyOn(acpDesktop, "resolveChatFileReference").mockImplementation(
      async (projectId, dest) => {
        if (projectId === "proj-2") return otherProject;
        if (dest === "exact") return exact;
        if (dest === "child") return child;
        if (dest === "sibling") return siblingPrefix;
        if (dest === "otherRoot") return otherRoot;
        return null;
      },
    );

    await resolveChatFileRefCached("proj-1", "root-1", "exact");
    await resolveChatFileRefCached("proj-1", "root-1", "child");
    await resolveChatFileRefCached("proj-1", "root-1", "sibling");
    await resolveChatFileRefCached("proj-1", "root-1,root-2", "otherRoot");
    await resolveChatFileRefCached("proj-1", "root-1", "missing");
    await resolveChatFileRefCached("proj-2", "root-1", "child");

    publishWorkspaceNotifySearch(
      notice({
        projectId: "proj-1",
        rootId: "root-1",
        relativePath: "src/dir",
        kind: "deleted",
      }),
    );

    expect(peekChatFileRefCache("proj-1", "root-1", "exact")).toBeUndefined();
    expect(peekChatFileRefCache("proj-1", "root-1", "child")).toBeUndefined();
    expect(peekChatFileRefCache("proj-1", "root-1", "sibling")).toEqual(
      siblingPrefix,
    );
    expect(
      peekChatFileRefCache("proj-1", "root-1,root-2", "otherRoot"),
    ).toEqual(otherRoot);
    expect(peekChatFileRefCache("proj-1", "root-1", "missing")).toBeNull();
    expect(peekChatFileRefCache("proj-2", "root-1", "child")).toEqual(
      otherProject,
    );
  });

  it("ignores changed notices and evicts all project entries on resync and ignored", async () => {
    const p1 = ref("root-1", "src/a.ts");
    const p2 = ref("root-2", "src/b.ts");
    vi.spyOn(acpDesktop, "resolveChatFileReference").mockImplementation(
      async (projectId, dest) => {
        if (dest === "missing") return null;
        return projectId === "proj-1" ? p1 : p2;
      },
    );

    await resolveChatFileRefCached("proj-1", "root-1", "src/a.ts");
    await resolveChatFileRefCached("proj-1", "root-1", "missing");
    await resolveChatFileRefCached("proj-2", "root-2", "src/b.ts");

    publishWorkspaceNotifySearch(
      notice({ projectId: "proj-1", kind: "changed" }),
    );
    expect(peekChatFileRefCache("proj-1", "root-1", "src/a.ts")).toEqual(p1);
    expect(peekChatFileRefCache("proj-1", "root-1", "missing")).toBeNull();

    publishWorkspaceNotifySearch(
      notice({ projectId: "proj-1", kind: "resync" }),
    );
    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/a.ts"),
    ).toBeUndefined();
    expect(peekChatFileRefCache("proj-1", "root-1", "missing")).toBeUndefined();
    expect(peekChatFileRefCache("proj-2", "root-2", "src/b.ts")).toEqual(p2);

    await resolveChatFileRefCached("proj-1", "root-1", "src/a.ts");
    await resolveChatFileRefCached("proj-1", "root-1", "missing");
    publishWorkspaceNotifySearch(
      notice({ projectId: "proj-1", kind: "ignored", relativePath: "dist" }),
    );
    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/a.ts"),
    ).toBeUndefined();
    expect(peekChatFileRefCache("proj-1", "root-1", "missing")).toBeUndefined();
    expect(peekChatFileRefCache("proj-2", "root-2", "src/b.ts")).toEqual(p2);
  });

  it("does not cache stale in-flight results when invalidated before resolution completes", async () => {
    let deliverFirst!: (value: ResolvedChatFileRef | null) => void;
    const fresh = ref("root-1", "src/raced.ts");
    const spy = vi
      .spyOn(acpDesktop, "resolveChatFileReference")
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            deliverFirst = resolve;
          }),
      )
      .mockResolvedValueOnce(fresh);

    const first = resolveChatFileRefCached("proj-1", "root-1", "src/raced.ts");
    publishWorkspaceNotifySearch(
      notice({
        projectId: "proj-1",
        rootId: "root-1",
        relativePath: "src/raced.ts",
        kind: "created",
      }),
    );

    const second = resolveChatFileRefCached("proj-1", "root-1", "src/raced.ts");
    expect(await second).toEqual(fresh);
    expect(spy).toHaveBeenCalledTimes(2);

    deliverFirst(null);
    expect(await first).toBeNull();
    expect(peekChatFileRefCache("proj-1", "root-1", "src/raced.ts")).toEqual(
      fresh,
    );
  });

  it("detaches the notify subscription on clearChatFileRefCache and re-subscribes lazily", async () => {
    vi.spyOn(acpDesktop, "resolveChatFileReference").mockResolvedValue(null);

    await resolveChatFileRefCached("proj-1", "root-1", "src/a.ts");
    clearChatFileRefCache();

    await resolveChatFileRefCached("proj-1", "root-1", "src/a.ts");
    expect(peekChatFileRefCache("proj-1", "root-1", "src/a.ts")).toBeNull();

    publishWorkspaceNotifySearch(
      notice({
        projectId: "proj-1",
        relativePath: "src/a.ts",
        kind: "created",
      }),
    );
    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/a.ts"),
    ).toBeUndefined();
  });

  it("keeps in-flight and unrelated negative entries intact during a burst of unrelated created notices", async () => {
    let deliverA!: (value: ResolvedChatFileRef | null) => void;
    const resolvedA = ref("root-1", "src/a.ts");
    const spy = vi
      .spyOn(acpDesktop, "resolveChatFileReference")
      .mockImplementation((_projectId, dest) => {
        if (dest === "src/a.ts") {
          return new Promise((resolve) => {
            deliverA = resolve;
          });
        }
        return Promise.resolve(null);
      });

    // Seed an unrelated negative cache entry and an in-flight lookup for src/a.ts.
    expect(
      await resolveChatFileRefCached(
        "proj-1",
        "root-1",
        "src/other-missing.ts",
      ),
    ).toBeNull();
    const inFlightA = resolveChatFileRefCached("proj-1", "root-1", "src/a.ts");

    // Simulate a burst of build/install created notices for unrelated files.
    for (let i = 0; i < 64; i += 1) {
      publishWorkspaceNotifySearch(
        notice({
          projectId: "proj-1",
          rootId: "root-1",
          relativePath: `dist/chunk-${i}.js`,
          kind: "created",
        }),
      );
    }
    publishWorkspaceNotifySearch(
      notice({
        projectId: "proj-1",
        rootId: "root-1",
        relativePath: "a.ts",
        kind: "created",
      }),
    );

    // Unrelated burst must not drop the in-flight lookup or unrelated cached nulls.
    const dedupedA = resolveChatFileRefCached("proj-1", "root-1", "src/a.ts");
    expect(dedupedA).toBe(inFlightA);
    expect(spy).toHaveBeenCalledTimes(2);
    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/other-missing.ts"),
    ).toBeNull();

    deliverA(resolvedA);
    expect(await inFlightA).toEqual(resolvedA);
    expect(peekChatFileRefCache("proj-1", "root-1", "src/a.ts")).toEqual(
      resolvedA,
    );
  });

  it("evicts only matching negative entries (including line-suffixed and descendant keys) on created", async () => {
    vi.spyOn(acpDesktop, "resolveChatFileReference").mockResolvedValue(null);

    await resolveChatFileRefCached("proj-1", "root-1", "src/a.ts");
    await resolveChatFileRefCached("proj-1", "root-1", "src/a.ts:42");
    await resolveChatFileRefCached("proj-1", "root-1", "src/b.ts");
    await resolveChatFileRefCached("proj-1", "root-1", "src/dir/nested.ts");

    publishWorkspaceNotifySearch(
      notice({
        projectId: "proj-1",
        rootId: "root-1",
        relativePath: "src/a.ts",
        kind: "created",
      }),
    );

    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/a.ts"),
    ).toBeUndefined();
    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/a.ts:42"),
    ).toBeUndefined();
    expect(peekChatFileRefCache("proj-1", "root-1", "src/b.ts")).toBeNull();
    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/dir/nested.ts"),
    ).toBeNull();

    // Creating an ancestor directory evicts cached negative descendants.
    publishWorkspaceNotifySearch(
      notice({
        projectId: "proj-1",
        rootId: "root-1",
        relativePath: "src/dir",
        kind: "created",
      }),
    );
    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/dir/nested.ts"),
    ).toBeUndefined();
    expect(peekChatFileRefCache("proj-1", "root-1", "src/b.ts")).toBeNull();
  });

  it("coalesces rapid resync/ignored bursts per project without disturbing other projects", async () => {
    let deliverOther!: (value: ResolvedChatFileRef | null) => void;
    const otherRef = ref("root-2", "src/other.ts");
    const freshRef = ref("root-1", "src/fresh.ts");

    vi.spyOn(acpDesktop, "resolveChatFileReference").mockImplementation(
      (projectId, dest) => {
        if (projectId === "proj-2") {
          return new Promise((resolve) => {
            deliverOther = resolve;
          });
        }
        return Promise.resolve(dest === "src/fresh.ts" ? freshRef : null);
      },
    );

    await resolveChatFileRefCached("proj-1", "root-1", "src/old.ts");
    const otherInFlight = resolveChatFileRefCached(
      "proj-2",
      "root-2",
      "src/other.ts",
    );

    for (let i = 0; i < 16; i += 1) {
      publishWorkspaceNotifySearch(
        notice({
          projectId: "proj-1",
          kind: i % 2 === 0 ? "resync" : "ignored",
        }),
      );
    }

    expect(
      peekChatFileRefCache("proj-1", "root-1", "src/old.ts"),
    ).toBeUndefined();

    // A new lookup resolved before the coalesced microtask sweep stays cached.
    expect(
      await resolveChatFileRefCached("proj-1", "root-1", "src/fresh.ts"),
    ).toEqual(freshRef);
    await Promise.resolve();
    expect(peekChatFileRefCache("proj-1", "root-1", "src/fresh.ts")).toEqual(
      freshRef,
    );

    // Project 2's in-flight request still resolves and caches cleanly.
    deliverOther(otherRef);
    expect(await otherInFlight).toEqual(otherRef);
    expect(peekChatFileRefCache("proj-2", "root-2", "src/other.ts")).toEqual(
      otherRef,
    );
  });
});
