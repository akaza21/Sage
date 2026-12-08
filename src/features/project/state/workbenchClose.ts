// Kept apart from the workspace watcher so the startup bundle does not carry
// it.

import { errorMessage } from "../../../domain/errors";
import { isTauriRuntime } from "../../../ports/desktopRuntime";
import {
  traceCloseStageNative,
  type CloseTraceStage,
  type CloseTraceStatus,
} from "../../../ports/workbenchNativePort";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { getEditorSettingsClose } from "../../../shared/state/settingWriteQueue";
import { currentProjectLayout } from "./projectProjection";
import type { WorkbenchState } from "../../../app/storeTypes";

type CloseStage = CloseTraceStage;
type CloseStageStatus = CloseTraceStatus;
let closeTraceQueue = Promise.resolve();

export function traceCloseStage(
  stage: CloseStage,
  status: CloseStageStatus,
): Promise<void> {
  if (!isTauriRuntime()) return Promise.resolve();
  return (closeTraceQueue = closeTraceQueue
    .then(() => traceCloseStageNative(stage, status))
    .catch(() => undefined));
}

async function runCloseStage(
  stage: CloseStage,
  work: () => Promise<void>,
): Promise<void> {
  void traceCloseStage(stage, "start");
  try {
    await work();
    void traceCloseStage(stage, "end");
  } catch (error) {
    void traceCloseStage(stage, "error");
    throw new Error(`Close ${stage} failed: ${errorMessage(error)}`, {
      cause: error,
    });
  }
}

/**
 * Through this hook the settings store and its catalogue stay out of the
 * startup bundle; until it binds nothing can be pending.
 */
let workspaceNotifyClose: (() => Promise<void>) | null = null;

export function bindWorkspaceNotifyClose(unbind: () => Promise<void>) {
  workspaceNotifyClose = unbind;
}

export async function closeLiveWorkbench(
  get: () => WorkbenchState,
): Promise<void> {
  const release = getEditorSettingsClose()?.hold();
  const epoch = get().nativeTransitionEpoch;
  try {
    await flushLiveWorkbench(get);
    await runCloseStage(
      "workspaceUnwatch",
      () => workspaceNotifyClose?.() ?? Promise.resolve(),
    );
    await runCloseStage("persistAndDestroy", () =>
      getWorkbenchPorts().project.persistProjectLayoutAndClose(
        currentProjectLayout(get()),
        epoch,
      ),
    );
  } finally {
    release?.();
  }
}

/** Persist disposable workbench state without unwatching or destroying its host. */
export async function flushLiveWorkbench(get: () => WorkbenchState) {
  const release = getEditorSettingsClose()?.hold();
  try {
    await runCloseStage("editorFlush", () => get().flushActiveEditor());
    await runCloseStage(
      "appearanceFlush",
      () => getEditorSettingsClose()?.flush() ?? Promise.resolve(),
    );
    const state = get();
    if (state.projectTransitioning) {
      throw new Error("Project layout mutation is already in progress");
    }
    const layout = currentProjectLayout(state);
    if (layout) {
      await getWorkbenchPorts().project.persistProjectLayout(
        layout,
        state.nativeTransitionEpoch,
      );
    }
    return layout;
  } finally {
    release?.();
  }
}
