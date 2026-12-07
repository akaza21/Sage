import type { StateCreator } from "zustand";
import { errorMessage } from "../../../domain/errors";
import type { AgentDiffRef } from "../../../domain/agentDiff";
import { agentDiffKey } from "../../../domain/agentDiffIdentity";
import {
  childResource,
  resourceKey,
  sameResource,
} from "../../../domain/resourceIdentity";
import type { RepositoryRef } from "../../../domain/repository";
import type { ResourceRef } from "../../../domain/resource";
import { runLoadDiff } from "../../../app/editor/diffLoad";
import {
  MAX_CACHED_DIRECTORIES,
  runLoadDirectory,
} from "../../../app/editor/directoryLoad";
import { editorNavigationUpdate } from "../../../app/workbenchSelectors";
import { matchesResourceIntent } from "../../../app/project/projectIntent";
import {
  hasCreateMoveOrTransition,
  hasFileMoveOrTransition,
} from "../../../app/project/projectProjection";
import { boundedExpandedUpdate } from "../../../app/editor/resourceStateHelpers";
import { resourceTabUpdate } from "../../../app/editor/resourceTabs";
import { useAgentArtifactAdmissionStore } from "../../../app/chat/agentArtifactAdmissionStore";
import { useAgentArtifactFollowStore } from "../../../app/chat/agentArtifactFollowStore";
import type { WorkbenchState } from "../../../app/storeTypes";
import { featureLoaders } from "../../../shared/state/featureAdapters";
import type { ResourceSlice } from "./types";

function forgetRemovedResourceAdmissions(
  before: readonly { id: string; kind: string }[],
  after: readonly { id: string; kind: string }[],
): void {
  const retained = new Set(after.map((t) => t.id));
  for (const tab of before) {
    if ((tab.kind === "file" || tab.kind === "diff") && !retained.has(tab.id)) {
      useAgentArtifactAdmissionStore.getState().forget(tab.id);
      useAgentArtifactFollowStore.getState().forgetTab(tab.id);
    }
  }
}

export const createResourceSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  ResourceSlice
> = (set, get) => {
  const commitOpenTab = async (
    kind: "file" | "diff",
    resource: ResourceRef,
    gen: number,
    projectId: string,
    repository?: RepositoryRef,
    diffRef?: AgentDiffRef,
    extraReady?: () => boolean,
  ) => {
    try {
      await get().flushActiveEditor();
    } catch (error) {
      set({ error: errorMessage(error) });
      return null;
    }
    const afterFlush = get();
    if (
      afterFlush.projectTransitioning ||
      (extraReady && !extraReady()) ||
      !matchesResourceIntent(afterFlush, gen, projectId, resource)
    )
      return null;
    const before = afterFlush.tabs;
    set((s) => resourceTabUpdate(s, kind, resource, repository, diffRef));
    const after = get();
    forgetRemovedResourceAdmissions(before, after.tabs);
    const tab = after.tabs.find((c) => c.id === after.activeTabId);
    if (
      tab?.kind !== kind ||
      !sameResource(tab.resource, resource) ||
      (diffRef
        ? !tab.diffRef || agentDiffKey(tab.diffRef) !== agentDiffKey(diffRef)
        : tab.diffRef)
    )
      return null;
    set({ activeEditor: null, ...editorNavigationUpdate() });
    return tab;
  };

  return {
    directoryListings: {},
    expandedDirectories: {},
    diffs: {},
    requestGenerations: {},
    requestIntentSequence: 0,

    openDiff: async (resource, repository, diffRef) => {
      const s0 = get();
      const { projectGeneration: gen } = s0;
      const projectId = s0.project?.id;
      const admission = diffRef ? await featureLoaders.admission() : undefined;
      const s1 = get();
      if (
        !projectId ||
        hasCreateMoveOrTransition(s1) ||
        (diffRef &&
          (!admission?.selectedSnapshotIsCurrent(s1, diffRef) || repository)) ||
        !matchesResourceIntent(s1, gen, projectId, resource)
      )
        return;
      const tab = await commitOpenTab(
        "diff",
        resource,
        gen,
        projectId,
        repository,
        diffRef,
        () =>
          !diffRef ||
          Boolean(admission?.selectedSnapshotIsCurrent(get(), diffRef)),
      );
      if (!tab) return;
      void get().loadDiff(resource, tab.repository ?? repository, tab.diffRef);
      void get().revealFile(resource);
    },

    openFile: async (resource) => {
      const s0 = get();
      const { projectGeneration: gen } = s0;
      const projectId = s0.project?.id;
      if (
        !projectId ||
        hasCreateMoveOrTransition(s0) ||
        !matchesResourceIntent(s0, gen, projectId, resource)
      )
        return;
      const existing = s0.tabs.find(
        (t) => t.kind === "file" && sameResource(t.resource, resource),
      );
      if (existing) {
        await s0.activateTab(existing.id);
        const s1 = get();
        if (
          !s1.projectTransitioning &&
          matchesResourceIntent(s1, gen, projectId, resource) &&
          s1.activeTabId === existing.id
        ) {
          const nav = editorNavigationUpdate();
          if (nav) set(nav);
        }
        return;
      }
      const tab = await commitOpenTab("file", resource, gen, projectId);
      if (!tab) return;
      await get().loadEditor(resource);
      void get().revealFile(resource);
    },

    loadDirectory: (resource, refresh) =>
      runLoadDirectory(get, set, resource, refresh),

    toggleDirectory: (resource) => {
      const s = get();
      if (hasFileMoveOrTransition(s)) return;
      const key = resourceKey(resource);
      const expanded = !s.expandedDirectories[key];
      set((state) => {
        let next = { ...state.expandedDirectories };
        if (expanded) {
          next = boundedExpandedUpdate(next, [key], MAX_CACHED_DIRECTORIES);
        } else if (state.directoryListings[key]?.phase === "loading") {
          delete next[key];
          const directoryListings = { ...state.directoryListings };
          delete directoryListings[key];
          return { expandedDirectories: next, directoryListings };
        } else {
          delete next[key];
        }
        return { expandedDirectories: next };
      });
      if (expanded) void get().loadDirectory(resource);
    },

    selectDirectory: (resource) => {
      if (hasFileMoveOrTransition(get())) return;
      set({
        selectedRootId: resource.rootId,
        selectedResource: resource,
        fileCreateError: null,
        fileCreateNotice: null,
        folderCreateError: null,
        folderCreateNotice: null,
        fileRenameError: null,
        fileRenameNotice: null,
      });
    },

    revealFile: async (resource) => {
      if (hasFileMoveOrTransition(get())) return;
      const parts = resource.relativePath.split("/").filter(Boolean);
      const parents = parts
        .slice(0, -1)
        .map((_, i) =>
          childResource(resource.rootId, parts.slice(0, i + 1).join("/")),
        );
      set((state) => ({
        expandedDirectories: boundedExpandedUpdate(
          state.expandedDirectories,
          parents.map(resourceKey),
          MAX_CACHED_DIRECTORIES,
        ),
      }));
      await Promise.all(parents.map((p) => get().loadDirectory(p)));
    },

    loadDiff: (resource, repository, diffRef) =>
      runLoadDiff(get, set, resource, repository, diffRef),
  };
};
