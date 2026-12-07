import { useWorkbenchStore } from "../../../app/store";
import { sameResource } from "../../../domain/resourceIdentity";
import type { ResourceRef } from "../../../domain/workbench";
import type {
  ScopedWorkbenchStore,
  ScopedWorkbenchView,
} from "../../../app/storeTypes";

// <keys>
export type SearchWorkbenchKey =
  | "activeEditor"
  | "diffs"
  | "flushActiveEditor"
  | "openFileLocation"
  | "project"
  | "projectGeneration"
  | "projectTransitioning"
  | "refreshRepository"
  | "tabs";
// </keys>

export const useSearchWorkbench: ScopedWorkbenchStore<SearchWorkbenchKey> =
  useWorkbenchStore;

/** The search feature's view of the workbench state. */
export type SearchWorkbenchView = ScopedWorkbenchView<SearchWorkbenchKey>;

/** The active editor when it is ready and shows `file`, else null. */
export function selectReadyEditorFor(
  state: Pick<SearchWorkbenchView, "activeEditor">,
  file: ResourceRef,
) {
  const editor = state.activeEditor;
  return editor?.phase === "ready" && sameResource(editor.resource, file)
    ? editor
    : null;
}

/**
 * Where `file`'s unsaved edits live: the active editor, another tab's held
 * buffer, or nowhere when its tab is clean or closed.
 */
export function selectUnsavedEdits(
  state: Pick<SearchWorkbenchView, "tabs" | "activeEditor">,
  file: ResourceRef,
): "editor" | "buffer" | null {
  const tab = state.tabs.find(
    (candidate) =>
      candidate.kind === "file" &&
      !!candidate.resource &&
      sameResource(candidate.resource, file),
  );
  if (!tab?.dirty) return null;
  return selectReadyEditorFor(state, file) ? "editor" : "buffer";
}
