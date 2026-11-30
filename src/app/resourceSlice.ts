import type { StateCreator } from "zustand";

import { errorMessage } from "../domain/errors";
import type { AgentDiffRef } from "../domain/agentDiff";
import { agentDiffKey } from "../domain/agentDiffIdentity";
import { runLoadDiff } from "./diffLoad";
import { MAX_CACHED_DIRECTORIES, runLoadDirectory } from "./directoryLoad";
import {
  childResource,
  resourceKey,
  sameResource,
} from "../domain/resourceIdentity";
import type {
  DirectoryListing,
  FileDiff,
  RepositoryRef,
  ResourceRef,
} from "../domain/workbench";
import { editorNavigationUpdate } from "./editorNavigation";
import { matchesResourceIntent } from "./projectIntent";
import {
  hasCreateMoveOrTransition,
  hasFileMoveOrTransition,
} from "./projectProjection";
import { boundedExpandedUpdate } from "./resourceStateHelpers";
import { resourceTabUpdate } from "./resourceTabs";
import { useAgentArtifactAdmissionStore } from "./agentArtifactAdmissionStore";
import { useAgentArtifactFollowStore } from "./agentArtifactFollowStore";
import type { ResourceState, WorkbenchState } from "./store";

function forgetRemovedResourceAdmissions(
  before: readonly { id: string; kind: string }[],
  after: readonly { id: string; kind: string }[],
): void {
  const retainedIds = new Set(after.map((tab) => tab.id));
  for (const tab of before) {
    if (
      (tab.kind === "file" || tab.kind === "diff") &&
      !retainedIds.has(tab.id)
    ) {
      useAgentArtifactAdmissionStore.getState().forget(tab.id);
      useAgentArtifactFollowStore.getState().forgetTab(tab.id);
    }
  }
}

export interface ResourceSlice {
  directoryListings: Record<string, ResourceState<DirectoryListing>>;
  expandedDirectories: Record<string, boolean>;
  diffs: Record<string, ResourceState<FileDiff>>;
  requestGenerations: Record<string, number>;
  requestIntentSequence: number;
  openDiff: (
    resource: ResourceRef,
    repository?: RepositoryRef,
    diffRef?: AgentDiffRef,
  ) => Promise<void>;
  openFile: (resource: ResourceRef) => Promise<void>;
  loadDirectory: (resource: ResourceRef, refresh?: boolean) => Promise<void>;
  toggleDirectory: (resource: ResourceRef) => void;
  selectDirectory: (resource: ResourceRef) => void;
  revealFile: (resource: ResourceRef) => Promise<void>;
  loadDiff: (
    resource: ResourceRef,
    repository?: RepositoryRef,
    diffRef?: AgentDiffRef,
  ) => Promise<void>;
}

export { MAX_CACHED_DIRECTORIES } from "./directoryLoad";

export const createResourceSlice: StateCreator<
  WorkbenchState,
  [],
  [],
  ResourceSlice
> = (set, get) => {
  const commitOpenTab = async (
    kind: "file" | "diff",
    resource: ResourceRef,
    generation: number,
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
      !matchesResourceIntent(afterFlush, generation, projectId, resource)
    ) {
      return null;
    }
    const tabsBeforeOpen = afterFlush.tabs;
    set((state) =>
      resourceTabUpdate(state, kind, resource, repository, diffRef),
    );
    const afterSet = get();
    forgetRemovedResourceAdmissions(tabsBeforeOpen, afterSet.tabs);
    const tab = afterSet.tabs.find(
      (candidate) => candidate.id === afterSet.activeTabId,
    );
    if (
      tab?.kind !== kind ||
      !sameResource(tab.resource, resource) ||
      (diffRef
        ? !tab.diffRef || agentDiffKey(tab.diffRef) !== agentDiffKey(diffRef)
        : tab.diffRef)
    ) {
      return null;
    }
    set({
      activeEditor: null,
      ...editorNavigationUpdate(),
    });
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
      const generation = s0.projectGeneration;
      const projectId = s0.project?.id;
      const snapshotAdmission = diffRef
        ? await import("./agentDiffAdmission")
        : undefined;
      const s1 = get();
      if (
        !projectId ||
        hasCreateMoveOrTransition(s1) ||
        (diffRef &&
          (!snapshotAdmission?.selectedSnapshotIsCurrent(s1, diffRef) ||
            repository)) ||
        !matchesResourceIntent(s1, generation, projectId, resource)
      ) {
        return;
      }
      const tab = await commitOpenTab(
        "diff",
        resource,
        generation,
        projectId,
        repository,
        diffRef,
        () =>
          !diffRef ||
          Boolean(snapshotAdmission?.selectedSnapshotIsCurrent(get(), diffRef)),
      );
      if (!tab) return;
      void get().loadDiff(resource, tab.repository ?? repository, tab.diffRef);
      void get().revealFile(resource);
    },

    openFile: async (resource) => {
      const s0 = get();
      const generation = s0.projectGeneration;
      const projectId = s0.project?.id;
      if (
        !projectId ||
        hasCreateMoveOrTransition(s0) ||
        !matchesResourceIntent(s0, generation, projectId, resource)
      ) {
        return;
      }
      const existing = s0.tabs.find(
        (tab) => tab.kind === "file" && sameResource(tab.resource, resource),
      );
      if (existing) {
        await s0.activateTab(existing.id);
        const s1 = get();
        if (
          !s1.projectTransitioning &&
          matchesResourceIntent(s1, generation, projectId, resource) &&
          s1.activeTabId === existing.id
        ) {
          const navigation = editorNavigationUpdate();
          if (navigation) set(navigation);
        }
        return;
      }
      const tab = await commitOpenTab("file", resource, generation, projectId);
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
      if (expanded) {
        void get().loadDirectory(resource);
      }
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
        .map((_, index) =>
          childResource(resource.rootId, parts.slice(0, index + 1).join("/")),
        );
      set((state) => ({
        expandedDirectories: boundedExpandedUpdate(
          state.expandedDirectories,
          parents.map(resourceKey),
          MAX_CACHED_DIRECTORIES,
        ),
      }));
      await Promise.all(parents.map((parent) => get().loadDirectory(parent)));
    },

    loadDiff: (resource, repository, diffRef) =>
      runLoadDiff(get, set, resource, repository, diffRef),
  };
};
