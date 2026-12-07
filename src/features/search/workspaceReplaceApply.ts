// Loads with the first preview, so the Replace row carries none of it.

import {
  enqueueEditorOperation,
  tabsWithEditorUpdate,
} from "../../app/editor/editorOperations";
import { matchesProjectIntent } from "../../app/project/projectIntent";
import { useWorkbenchStore } from "../../app/store";
import { resourceKey, sameResource } from "../../domain/resourceIdentity";
import type { EditorDocument } from "../../domain/editor";
import type { ResourceRef } from "../../domain/resource";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { getFileEditorController, type EditorStateBridge } from "../files";
import { featureLoaders } from "../../shared/state/featureAdapters";
import type {
  ReplaceFileProblem,
  ReplaceOutcome,
  ReplacePlan,
  WorkspaceReplaceGateway,
} from "./workspaceReplace";
import { problemFrom, unsavedEdits } from "./workspaceReplacePlan";

export { WorkspaceReplaceDialog } from "./WorkspaceReplaceDialog";

const STALE_MESSAGE = "it was edited since the preview; search again";
const staleError = () => new Error(STALE_MESSAGE);

async function replaceInEditor(
  file: ResourceRef,
  text: string,
  content: string,
) {
  const { replaceEditorText } = await featureLoaders.textReplace();
  const result = replaceEditorText(resourceKey(file), text, content);
  if (result === "missing") throw new Error("its editor is not showing");
  if (result === "changed") throw staleError();
}

async function replaceInBuffer(
  file: ResourceRef,
  planned: EditorDocument,
  content: string,
) {
  const editor = getWorkbenchPorts().editor;
  const document = await editor.openEditorDocument(file);
  if (
    document.buffer.revision !== planned.buffer.revision ||
    document.buffer.content !== planned.buffer.content
  ) {
    throw staleError();
  }
  const revision = document.buffer.revision + 1;
  const ack = await editor.snapshotEditorBuffer({
    resource: file,
    base: document.base,
    lineEnding: document.lineEnding,
    content,
    revision,
  });
  // Only an ack that says this text is stored proves the change.
  if (ack.applied !== true || ack.revision !== revision) throw staleError();
}

type AppliedOnDisk = Awaited<ReturnType<WorkspaceReplaceGateway["apply"]>>;

const store = useWorkbenchStore;

function cleanEditorOf(file: ResourceRef) {
  const editor = store.getState().activeEditor;
  if (
    editor?.phase !== "ready" ||
    !sameResource(editor.resource, file) ||
    editor.persisting ||
    editor.saving ||
    editor.revision !== editor.persistedRevision ||
    unsavedEdits(file)
  ) {
    return null;
  }
  return editor;
}

const editorBridge: EditorStateBridge = {
  getActiveEditor: () => store.getState().activeEditor,
  setActiveEditor: (editor, update) =>
    store.setState((state) => ({
      activeEditor: editor,
      tabs: tabsWithEditorUpdate(state.tabs, editor.resource, update),
    })),
};

/** Checked once the queued operation runs, so an edit made meanwhile is never dropped. */
function reopenIfUnchanged(file: ResourceRef, revision: number) {
  const { project, projectGeneration } = store.getState();
  const projectId = project?.id;
  if (!projectId) return Promise.resolve();
  const unchanged = () => {
    const state = store.getState();
    return (
      !state.projectTransitioning &&
      matchesProjectIntent(state, projectGeneration, projectId) &&
      cleanEditorOf(file)?.revision === revision
    );
  };
  return enqueueEditorOperation(async () => {
    if (!unchanged()) return;
    await getFileEditorController().load(file, editorBridge, unchanged);
  }).catch(() => undefined);
}

export async function applyReplacePlan(
  plan: ReplacePlan,
  gateway: WorkspaceReplaceGateway,
): Promise<ReplaceOutcome> {
  const problems: ReplaceFileProblem[] = [];
  let matchCount = 0;
  let fileCount = 0;
  for (const file of plan.files) {
    const { target } = file;
    if (target.kind === "disk") continue;
    try {
      await (target.kind === "editor"
        ? replaceInEditor(file.resource, target.text, target.content)
        : replaceInBuffer(file.resource, target.document, target.content));
      matchCount += file.count;
      fileCount += 1;
    } catch (error) {
      problems.push(problemFrom(file.resource, "stale", error));
    }
  }
  let onDisk = plan.files.filter((file) => file.target.kind === "disk");
  if (!onDisk.length) return { matchCount, fileCount, problems };
  await store
    .getState()
    .flushActiveEditor()
    .catch(() => undefined);
  const reopen = new Map<string, number>();
  let applied: AppliedOnDisk;
  try {
    applied = await enqueueEditorOperation(() => {
      onDisk = onDisk.filter((file) => {
        if (unsavedEdits(file.resource)) {
          problems.push({
            resource: file.resource,
            kind: "stale",
            message: STALE_MESSAGE,
          });
          return false;
        }
        const editor = cleanEditorOf(file.resource);
        if (editor) reopen.set(resourceKey(file.resource), editor.revision);
        return true;
      });
      if (!onDisk.length) {
        return Promise.resolve<AppliedOnDisk>({ replaced: [], problems: [] });
      }
      return gateway.apply({
        projectId: plan.projectId,
        expectedTransitionEpoch: plan.transitionEpoch,
        spec: plan.spec,
        files: onDisk.map((file) => ({
          resource: file.resource,
          fingerprint:
            file.target.kind === "disk" ? file.target.fingerprint : "",
          ...(plan.only && { only: plan.only }),
        })),
      });
    });
  } catch (error) {
    for (const file of onDisk) {
      problems.push(problemFrom(file.resource, "refused", error));
    }
    return { matchCount, fileCount, problems };
  }
  problems.push(...applied.problems);
  for (const file of applied.replaced) {
    matchCount += file.count;
    fileCount += 1;
  }
  for (const entry of [
    ...applied.replaced,
    ...applied.problems.filter((p) => p.kind === "keptUnsaved"),
  ]) {
    const revision = reopen.get(resourceKey(entry.resource));
    if (revision !== undefined)
      await reopenIfUnchanged(entry.resource, revision);
  }
  return { matchCount, fileCount, problems };
}
