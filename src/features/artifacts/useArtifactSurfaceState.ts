import { useEffect, useState } from "react";
import { useWorkbenchStore } from "../../app/store";
import { isArtifactAnnotation } from "../../domain/artifactAnnotationContext";
import { errorMessage } from "../../domain/errors";
import { invokeNative } from "../../ports/nativeInvoke";
import { useArtifactSummary } from "../../shared/state/chatArtifactsStore";
import type { ArtifactViewMode } from "./ArtifactSurfaceHeader";
import {
  attachArtifactAnnotationToChat,
  copyArtifactText,
  detachArtifactAnnotationFromChat,
  submitPromptToChat,
  toArtifactAnnotationContext,
} from "./artifactActions";
import { artifactsDesktop } from "./artifactsDesktop";
import { upsertChatArtifact } from "./artifactStoreActions";
import { triggerBlobDownload } from "./diagramExport";
import {
  parseArtifactRecord,
  type ArtifactAnnotation,
  type ArtifactKind,
  type ArtifactRecord,
} from "./types";

const DOWNLOAD_META: Record<ArtifactKind, readonly [string, string]> = {
  markdown: ["md", "markdown"],
  diagram: ["mmd", "plain"],
  html: ["html", "html"],
};

const defaultUi = (key: string) => ({
  key,
  version: null as number | null,
  diff: false,
  mode: "preview" as ArtifactViewMode,
});

function sanitizeFilename(title: string): string {
  return (
    title
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 64) || "artifact"
  );
}

/** Coordinates loading, version diffs, annotations, and inline Markdown saves. */
export function useArtifactSurfaceState({
  projectId,
  chatId,
  artifactId,
  onRestorePane,
}: {
  projectId: string;
  chatId: string;
  artifactId: string;
  onRestorePane?: () => void;
}) {
  const targetKey = `${projectId}\u0000${chatId}\u0000${artifactId}`;
  const liveSummary = useArtifactSummary(chatId, artifactId);
  const [uiState, setUiState] = useState(() => defaultUi(targetKey));
  const [reloadNonce, setReloadNonce] = useState(0);
  const [loadState, setLoadState] = useState<{
    fetchKey: string;
    record: ArtifactRecord | null;
    error: string | null;
  } | null>(null);
  const [diffResult, setDiffResult] = useState<{
    diffKey: string;
    record: ArtifactRecord | null;
  } | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [busyAnnotationId, setBusyAnnotationId] = useState<string | null>(null);
  const [savingEdit, setSavingEdit] = useState(false);

  const ui = uiState.key === targetKey ? uiState : defaultUi(targetKey);
  const updateUi = (
    fn: (cur: ReturnType<typeof defaultUi>) => ReturnType<typeof defaultUi>,
  ) => setUiState((p) => fn(p.key === targetKey ? p : defaultUi(targetKey)));

  const makeKey = (
    ver: number | "latest",
    s?: {
      version: number;
      updatedAt: number;
      unresolvedAnnotationCount: number;
    } | null,
  ) =>
    `${targetKey}:${ver}:${s?.version ?? 0}:${s?.updatedAt ?? 0}:${s?.unresolvedAnnotationCount ?? 0}:${reloadNonce}`;
  const fetchKey = makeKey(ui.version ?? "latest", liveSummary);

  useEffect(() => {
    if (artifactId.startsWith("stream:")) return;
    let active = true;
    void artifactsDesktop
      .readChatArtifact(projectId, chatId, artifactId, ui.version ?? undefined)
      .then((loaded) => {
        if (!active) return;
        setLoadState({ fetchKey, record: loaded, error: null });
        upsertChatArtifact(loaded);
      })
      .catch((err) => {
        if (!active) return;
        setLoadState((prev) => ({
          fetchKey,
          record: prev?.record?.id === artifactId ? prev.record : null,
          error: errorMessage(err),
        }));
      });
    return () => {
      active = false;
    };
  }, [artifactId, chatId, fetchKey, projectId, ui.version]);

  const record = loadState?.record?.id === artifactId ? loadState.record : null;
  const activeVersion = record?.requestedVersion ?? 1;
  const diffKey = `${targetKey}:${activeVersion}`;
  useEffect(() => {
    if (!ui.diff || activeVersion <= 1) return;
    let active = true;
    void artifactsDesktop
      .readChatArtifact(projectId, chatId, artifactId, activeVersion - 1)
      .then((prev) => active && setDiffResult({ diffKey, record: prev }))
      .catch(() => active && setDiffResult({ diffKey, record: null }));
    return () => {
      active = false;
    };
  }, [activeVersion, artifactId, chatId, diffKey, projectId, ui.diff]);

  const refresh = () => {
    setActionError(null);
    setReloadNonce((n) => n + 1);
  };

  const fail = (err: unknown) => setActionError(errorMessage(err));

  const runAnnotationOp = (
    annotationId: string,
    op: () => Promise<boolean>,
    detach: boolean,
  ) => {
    if (!record) return;
    setBusyAnnotationId(annotationId);
    void op()
      .then(() => {
        if (detach)
          detachArtifactAnnotationFromChat(chatId, record.id, annotationId);
        refresh();
      })
      .catch(fail)
      .finally(() => setBusyAnnotationId(null));
  };

  const submitToChat = (prompt: string, includeUnresolved = true) => {
    if (!record) return;
    void submitPromptToChat(chatId, prompt, {
      contexts: includeUnresolved
        ? record.unresolvedAnnotations.map((a) =>
            toArtifactAnnotationContext(record, a),
          )
        : undefined,
      onRestorePane,
    });
  };

  const scope = record ? { projectId, chatId, artifactId: record.id } : null;

  return {
    targetKey,
    record,
    previousRecord:
      ui.diff && activeVersion > 1 && diffResult?.diffKey === diffKey
        ? diffResult.record
        : null,
    loading: !record && loadState?.fetchKey !== fetchKey,
    error:
      actionError ??
      (loadState?.fetchKey === fetchKey ? loadState.error : null),
    showDiff: ui.diff,
    viewMode: ui.mode,
    copied,
    busyAnnotationId,
    savingEdit,
    setSelectedVersion: (version: number | null) =>
      updateUi((cur) => ({
        ...cur,
        version,
        diff: version !== null && version <= 1 ? false : cur.diff,
      })),
    setViewMode: (mode: ArtifactViewMode) =>
      updateUi((cur) => ({ ...cur, mode, diff: false })),
    toggleDiff: () => updateUi((cur) => ({ ...cur, diff: !cur.diff })),
    handleCopy: () => {
      if (record) void copyArtifactText(record.content, setCopied);
    },
    handleDownload: () => {
      if (!record) return;
      const isRawSvg =
        record.kind === "diagram" &&
        /^\s*(?:<\?xml[\s\S]*?\?>\s*)?<svg\b/iu.test(record.content);
      const [ext, sub] = DOWNLOAD_META[record.kind];
      triggerBlobDownload(
        `${sanitizeFilename(record.title)}-v${record.requestedVersion}.${isRawSvg ? "svg" : ext}`,
        new Blob([record.content], {
          type: isRawSvg
            ? "image/svg+xml;charset=utf-8"
            : `text/${sub};charset=utf-8`,
        }),
      );
    },
    handleCreateAnnotation: async (input: {
      quote: string;
      anchor: string;
      comment: string;
      version: number;
    }): Promise<boolean> => {
      if (!record || !scope) return false;
      try {
        const created = await artifactsDesktop.createArtifactAnnotation({
          ...scope,
          ...input,
        });
        attachArtifactAnnotationToChat(chatId, record, created);
        refresh();
        return true;
      } catch (err) {
        fail(err);
        return false;
      }
    },
    handleToggleAttach: (annotation: ArtifactAnnotation) => {
      if (!record) return;
      const attached = useWorkbenchStore
        .getState()
        .chatUiById[chatId]?.attachedContext.some(
          (ctx) =>
            isArtifactAnnotation(ctx) &&
            ctx.artifactId === record.id &&
            ctx.annotationId === annotation.id,
        );
      if (attached)
        detachArtifactAnnotationFromChat(chatId, record.id, annotation.id);
      else attachArtifactAnnotationToChat(chatId, record, annotation);
    },
    handleResolveAnnotation: (annotationId: string, resolved: boolean) => {
      if (!scope) return;
      runAnnotationOp(
        annotationId,
        () =>
          artifactsDesktop.resolveArtifactAnnotation({
            ...scope,
            annotationId,
            resolved,
          }),
        resolved,
      );
    },
    handleDeleteAnnotation: (annotationId: string) => {
      if (!scope) return;
      runAnnotationOp(
        annotationId,
        () =>
          artifactsDesktop.deleteArtifactAnnotation({
            ...scope,
            annotationId,
          }),
        true,
      );
    },
    submitReview: () => {
      if (!record || record.unresolvedAnnotations.length === 0) return;
      const count = record.unresolvedAnnotations.length;
      submitToChat(
        `Please address the ${count} review comment${count === 1 ? "" : "s"} on "${record.title}" (v${record.requestedVersion}).`,
      );
    },
    handleProceed: () => {
      if (record)
        submitToChat(
          `Proceed with "${record.title}" (v${record.requestedVersion}).`,
        );
    },
    handleSaveEdit: async (nextContent: string): Promise<boolean> => {
      if (!scope) return false;
      setSavingEdit(true);
      setActionError(null);
      try {
        const updated = parseArtifactRecord(
          await invokeNative<unknown>("update_chat_artifact", {
            request: { ...scope, content: nextContent },
          }),
        );
        if (!updated) throw new Error("Artifact payload failed validation.");
        setLoadState({
          fetchKey: makeKey("latest", updated),
          record: updated,
          error: null,
        });
        upsertChatArtifact(updated);
        setUiState(defaultUi(targetKey));
        return true;
      } catch (err) {
        fail(err);
        return false;
      } finally {
        setSavingEdit(false);
      }
    },
    handleQuickAction: (prompt: string) => submitToChat(prompt, false),
  };
}
