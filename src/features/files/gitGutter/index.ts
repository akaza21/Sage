import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { createGutterBaseCache } from "./gitGutterBase";
import {
  attachGitGutter,
  type GitGutter,
  type KnownText,
} from "./gitGutterExtension";
import { sharedGutterWorkerPool } from "./gutterWorkerClient";
import type { EditorView } from "@codemirror/view";
import { useFilesWorkbench, type FilesWorkbenchView } from "../state/selectors";
import { sameResource } from "../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../domain/workbench";

let cache: ReturnType<typeof createGutterBaseCache> | null = null;

export function gutterBases() {
  cache ??= createGutterBaseCache((resource, knownOid) =>
    getWorkbenchPorts().repository.getFileGitBase(resource, knownOid),
  );
  return cache;
}

export function attachSharedGitGutter(
  view: EditorView,
  knownText: KnownText,
): GitGutter {
  return attachGitGutter(view, sharedGutterWorkerPool(), knownText);
}

export function watchGitGutterBase(handle: GitGutter, resource: ResourceRef) {
  let current = true;
  let loading = false;
  let again = false;
  const load = () => {
    if (loading) {
      again = true;
      return;
    }
    loading = true;
    again = false;
    void gutterBases()
      .load(resource)
      .then(
        (base) => current && handle.setBase(base),
        () => current && handle.setBase(null),
      )
      .finally(() => {
        loading = false;
        if (current && again) load();
      });
  };
  load();
  const rootOf = (state: FilesWorkbenchView) =>
    state.repositories.roots.find((root) => root.rootId === resource.rootId);
  // Store subscription, not a selector: unchanged refreshes share root identity
  // (including `blobHash` for every tracked change), so inactive editors and
  // files whose `blobHash` did not move skip redundant `getFileGitBase` spawns.
  const unsubscribe = useFilesWorkbench.subscribe((state, previous) => {
    const nextRoot = rootOf(state);
    if (nextRoot !== rootOf(previous)) {
      load();
      return;
    }
    if (
      previous.repositoryRefreshing &&
      !state.repositoryRefreshing &&
      sameResource(state.activeEditor?.resource, resource)
    ) {
      const entry = nextRoot?.changes.find(
        (change) => change.resource.relativePath === resource.relativePath,
      );
      if (!entry || entry.blobHash == null) load();
    }
  });
  return () => {
    current = false;
    unsubscribe();
  };
}

export type { GitGutter };
