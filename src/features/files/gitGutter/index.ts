import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { createGutterBaseCache } from "./gitGutterBase";
import {
  attachGitGutter,
  type GitGutter,
  type KnownText,
} from "./gitGutterExtension";
import { sharedGutterWorkerPool } from "./gutterWorkerClient";
import type { EditorView } from "@codemirror/view";
import { subscribeGitGutterRepository } from "../state/editorConflictSelectors";
import type { ResourceRef } from "../../../domain/resource";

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
  const unsubscribe = subscribeGitGutterRepository(resource, load);
  return () => {
    current = false;
    unsubscribe();
  };
}

export type { GitGutter };
