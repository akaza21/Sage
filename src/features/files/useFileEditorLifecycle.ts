import { useEffect } from "react";

import { useEditorSettingsStore } from "../../app/editorSettingsStore";
import { sameResource } from "../../domain/resourceIdentity";
import type {
  EditorLifecycleState,
  FileEditorController,
} from "./fileEditorController";

export const EDITOR_AUTO_SAVE_DELAY_MS = 1_000;

interface FileEditorLifecycleOptions {
  resource: Parameters<typeof sameResource>[0];
  editor: EditorLifecycleState | null;
  dirty?: boolean;
  readOnly?: boolean;
  skipPeriodicSnapshot?: boolean;
  loadEditor(
    resource: NonNullable<Parameters<typeof sameResource>[0]>,
  ): Promise<void>;
  flushActiveEditor(): Promise<void>;
  saveActiveEditor?(): Promise<boolean>;
}

export function useFileEditorLifecycle(
  controller: FileEditorController,
  {
    resource,
    editor,
    dirty = false,
    readOnly = false,
    skipPeriodicSnapshot = false,
    loadEditor,
    flushActiveEditor,
    saveActiveEditor,
  }: FileEditorLifecycleOptions,
) {
  const autoSave = useEditorSettingsStore(
    (state) => state.settings["files.autoSave"],
  );
  const ready =
    !!resource &&
    editor?.phase === "ready" &&
    sameResource(editor.resource, resource);
  const revision = editor?.revision ?? 0;
  const persisted = editor?.persistedRevision ?? 0;
  const canAutoSave =
    ready &&
    autoSave === "afterDelay" &&
    !!saveActiveEditor &&
    !readOnly &&
    dirty &&
    !editor.saving &&
    !editor.document?.conflict &&
    editor.unstored === undefined &&
    editor.message === null;

  useEffect(() => {
    if (resource) void loadEditor(resource);
  }, [loadEditor, resource]);

  useEffect(() => {
    if (!ready || skipPeriodicSnapshot || revision <= persisted) return;
    return controller.scheduleSnapshot(flushActiveEditor);
  }, [
    controller,
    flushActiveEditor,
    persisted,
    ready,
    revision,
    skipPeriodicSnapshot,
  ]);

  useEffect(() => {
    if (!canAutoSave) return;
    const timer = window.setTimeout(
      () => void saveActiveEditor(),
      EDITOR_AUTO_SAVE_DELAY_MS,
    );
    return () => window.clearTimeout(timer);
  }, [canAutoSave, revision, saveActiveEditor]);
}
