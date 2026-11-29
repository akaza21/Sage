import { useCallback, useEffect, useState } from "react";
import { useWorkbenchStore } from "../../app/store";
import { isArtifactAnnotation } from "../../domain/artifactAnnotationContext";
import { ArrowRight } from "../../ui/leanIcons";
import { useArtifactSummary } from "../../workbench/chatArtifactsStore";
import { upsertChatArtifact } from "./artifactStoreActions";
import { ArtifactDiagramView } from "./ArtifactDiagramView";
import { ArtifactDiffView } from "./ArtifactDiffView";
import { ArtifactHtmlView } from "./ArtifactHtmlView";
import { ArtifactMarkdownView } from "./ArtifactMarkdownView";
import { ArtifactSurfaceHeader } from "./ArtifactSurfaceHeader";
import {
  attachArtifactAnnotationToChat,
  detachArtifactAnnotationFromChat,
  submitPromptToChat,
  toArtifactAnnotationContext,
} from "./artifactActions";
import { artifactsDesktop } from "./artifactsDesktop";
import { triggerBlobDownload } from "./diagramExport";
import type { ArtifactAnnotation, ArtifactKind, ArtifactRecord } from "./types";
import "./artifact-surface.css";

export { ArtifactsListView } from "./ArtifactsListView";
export interface ArtifactSurfaceProps {
  projectId: string;
  chatId: string;
  artifactId: string;
  maximized?: boolean;
  onToggleFullView?: () => void;
  onRestorePane?: () => void;
}

const DOWNLOAD_META: Record<ArtifactKind, { ext: string; mime: string }> = {
  markdown: { ext: "md", mime: "text/markdown;charset=utf-8" },
  diagram: { ext: "mmd", mime: "text/plain;charset=utf-8" },
  html: { ext: "html", mime: "text/html;charset=utf-8" },
};

function sanitizeFilename(title: string): string {
  const slug = title
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64);
  return slug || "artifact";
}

export function ArtifactSurface({
  projectId,
  chatId,
  artifactId,
  maximized = false,
  onToggleFullView,
  onRestorePane,
}: ArtifactSurfaceProps) {
  const targetKey = `${projectId}\u0000${chatId}\u0000${artifactId}`;
  const liveSummary = useArtifactSummary(chatId, artifactId);
  const [versionState, setVersionState] = useState<{
    targetKey: string;
    version: number | null;
  }>({ targetKey, version: null });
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
  const [diffToggle, setDiffToggle] = useState<{
    targetKey: string;
    open: boolean;
  }>({ targetKey, open: false });
  const [actionError, setActionError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [busyAnnotationId, setBusyAnnotationId] = useState<string | null>(null);

  const selectedVersion =
    versionState.targetKey === targetKey ? versionState.version : null;
  const showDiff = diffToggle.targetKey === targetKey ? diffToggle.open : false;
  const setSelectedVersion = (version: number | null) =>
    setVersionState({ targetKey, version });
  const setShowDiff = (updater: boolean | ((value: boolean) => boolean)) =>
    setDiffToggle((prev) => {
      const current = prev.targetKey === targetKey ? prev.open : false;
      return {
        targetKey,
        open: typeof updater === "function" ? updater(current) : updater,
      };
    });

  const liveVersion = liveSummary?.version ?? 0;
  const liveUpdatedAt = liveSummary?.updatedAt ?? 0;
  const liveUnresolved = liveSummary?.unresolvedAnnotationCount ?? 0;
  const fetchKey = `${targetKey}:${selectedVersion ?? "latest"}:${liveVersion}:${liveUpdatedAt}:${liveUnresolved}:${reloadNonce}`;

  useEffect(() => {
    let active = true;
    void artifactsDesktop
      .readChatArtifact(
        projectId,
        chatId,
        artifactId,
        selectedVersion ?? undefined,
      )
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
          error: err instanceof Error ? err.message : String(err),
        }));
      });
    return () => {
      active = false;
    };
  }, [artifactId, chatId, fetchKey, projectId, selectedVersion]);

  const record = loadState?.record?.id === artifactId ? loadState.record : null;
  const loading = !record && loadState?.fetchKey !== fetchKey;
  const error =
    actionError ?? (loadState?.fetchKey === fetchKey ? loadState.error : null);

  const activeVersion = record?.requestedVersion ?? 1;
  const diffKey = `${targetKey}:${activeVersion}`;
  useEffect(() => {
    if (!showDiff || activeVersion <= 1) return;
    let active = true;
    void artifactsDesktop
      .readChatArtifact(projectId, chatId, artifactId, activeVersion - 1)
      .then((prev) => {
        if (active) setDiffResult({ diffKey, record: prev });
      })
      .catch(() => {
        if (active) setDiffResult({ diffKey, record: null });
      });
    return () => {
      active = false;
    };
  }, [activeVersion, artifactId, chatId, diffKey, projectId, showDiff]);

  const previousRecord =
    showDiff && activeVersion > 1 && diffResult?.diffKey === diffKey
      ? diffResult.record
      : null;

  const refresh = useCallback(() => {
    setActionError(null);
    setReloadNonce((n) => n + 1);
  }, []);

  const handleCopy = useCallback(async () => {
    if (!record) return;
    try {
      await navigator.clipboard?.writeText(record.content);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      // Clipboard unavailable in constrained webview contexts.
    }
  }, [record]);

  const handleDownload = useCallback(() => {
    if (!record) return;
    const isRawSvg =
      record.kind === "diagram" &&
      /^\s*(?:<\?xml[\s\S]*?\?>\s*)?<svg\b/iu.test(record.content);
    const meta = DOWNLOAD_META[record.kind];
    triggerBlobDownload(
      `${sanitizeFilename(record.title)}-v${record.requestedVersion}.${isRawSvg ? "svg" : meta.ext}`,
      new Blob([record.content], {
        type: isRawSvg ? "image/svg+xml;charset=utf-8" : meta.mime,
      }),
    );
  }, [record]);

  const handleCreateAnnotation = useCallback(
    async (input: {
      quote: string;
      anchor: string;
      comment: string;
      version: number;
    }): Promise<boolean> => {
      if (!record) return false;
      try {
        const created = await artifactsDesktop.createArtifactAnnotation({
          projectId,
          chatId,
          artifactId: record.id,
          version: input.version,
          quote: input.quote,
          anchor: input.anchor,
          comment: input.comment,
        });
        attachArtifactAnnotationToChat(chatId, record, created);
        refresh();
        return true;
      } catch (err) {
        setActionError(err instanceof Error ? err.message : String(err));
        return false;
      }
    },
    [chatId, projectId, record, refresh],
  );

  const handleToggleAttach = useCallback(
    (annotation: ArtifactAnnotation) => {
      if (!record) return;
      const attached = useWorkbenchStore
        .getState()
        .chatUiById[chatId]?.attachedContext.some(
          (ctx) =>
            isArtifactAnnotation(ctx) &&
            ctx.artifactId === record.id &&
            ctx.annotationId === annotation.id,
        );
      if (attached) {
        detachArtifactAnnotationFromChat(chatId, record.id, annotation.id);
      } else {
        attachArtifactAnnotationToChat(chatId, record, annotation);
      }
    },
    [chatId, record],
  );

  const handleResolveAnnotation = useCallback(
    (annotationId: string, resolved: boolean) => {
      if (!record) return;
      setBusyAnnotationId(annotationId);
      void artifactsDesktop
        .resolveArtifactAnnotation({
          projectId,
          chatId,
          artifactId: record.id,
          annotationId,
          resolved,
        })
        .then(() => {
          if (resolved) {
            detachArtifactAnnotationFromChat(chatId, record.id, annotationId);
          }
          refresh();
        })
        .catch((err) => {
          setActionError(err instanceof Error ? err.message : String(err));
        })
        .finally(() => setBusyAnnotationId(null));
    },
    [chatId, projectId, record, refresh],
  );

  const handleDeleteAnnotation = useCallback(
    (annotationId: string) => {
      if (!record) return;
      setBusyAnnotationId(annotationId);
      void artifactsDesktop
        .deleteArtifactAnnotation({
          projectId,
          chatId,
          artifactId: record.id,
          annotationId,
        })
        .then(() => {
          detachArtifactAnnotationFromChat(chatId, record.id, annotationId);
          refresh();
        })
        .catch((err) => {
          setActionError(err instanceof Error ? err.message : String(err));
        })
        .finally(() => setBusyAnnotationId(null));
    },
    [chatId, projectId, record, refresh],
  );

  const submitReview = useCallback(() => {
    if (!record || record.unresolvedAnnotations.length === 0) return;
    const contexts = record.unresolvedAnnotations.map((item) =>
      toArtifactAnnotationContext(record, item),
    );
    const count = contexts.length;
    void submitPromptToChat(
      chatId,
      `Please address the ${count} review comment${count === 1 ? "" : "s"} on "${record.title}" (v${record.requestedVersion}).`,
      { contexts, onRestorePane },
    );
  }, [chatId, onRestorePane, record]);

  const handleProceed = useCallback(() => {
    if (!record) return;
    const contexts = record.unresolvedAnnotations.map((item) =>
      toArtifactAnnotationContext(record, item),
    );
    void submitPromptToChat(
      chatId,
      `Proceed with "${record.title}" (v${record.requestedVersion}).`,
      { contexts, onRestorePane },
    );
  }, [chatId, onRestorePane, record]);

  if (loading && !record) {
    return (
      <div className="artifact-surface artifact-surface--empty">
        <p role="status" className="artifact-surface__loading">
          Loading artifact…
        </p>
      </div>
    );
  }

  if (error && !record) {
    return (
      <div className="artifact-surface artifact-surface--empty">
        <p role="alert" className="artifact-surface__error">
          {error}
        </p>
      </div>
    );
  }

  if (!record) return null;

  const unresolvedCount = record.unresolvedAnnotations.length;
  const hasFooter = unresolvedCount > 0 || record.actionable;

  return (
    <div className="artifact-surface" data-artifact-kind={record.kind}>
      <ArtifactSurfaceHeader
        record={record}
        showDiff={showDiff}
        copied={copied}
        maximized={maximized}
        onSelectVersion={(next) => {
          setSelectedVersion(next);
          if (next !== null && next <= 1) setShowDiff(false);
        }}
        onToggleDiff={() => setShowDiff((value) => !value)}
        onCopy={() => void handleCopy()}
        onDownload={handleDownload}
        onToggleFullView={onToggleFullView}
      />

      {error ? (
        <p role="alert" className="artifact-surface__error-banner">
          {error}
        </p>
      ) : null}

      <div className="artifact-surface__body">
        {showDiff && record.requestedVersion > 1 ? (
          previousRecord ? (
            <ArtifactDiffView
              previousVersion={previousRecord.requestedVersion}
              currentVersion={record.requestedVersion}
              previousContent={previousRecord.content}
              currentContent={record.content}
            />
          ) : (
            <p role="status" className="artifact-surface__loading">
              Loading version diff…
            </p>
          )
        ) : record.kind === "markdown" ? (
          <ArtifactMarkdownView
            artifact={record}
            busyAnnotationId={busyAnnotationId}
            onCreateAnnotation={handleCreateAnnotation}
            onToggleAttachAnnotation={handleToggleAttach}
            onResolveAnnotation={handleResolveAnnotation}
            onDeleteAnnotation={handleDeleteAnnotation}
            onSubmitReview={submitReview}
          />
        ) : record.kind === "diagram" ? (
          <ArtifactDiagramView source={record.content} title={record.title} />
        ) : (
          <ArtifactHtmlView html={record.content} title={record.title} />
        )}
      </div>

      {hasFooter ? (
        <footer className="artifact-surface__footer">
          {unresolvedCount > 0 ? (
            <button
              type="button"
              className="artifact-surface__btn artifact-surface__btn--primary"
              onClick={submitReview}
            >
              Submit Review ({unresolvedCount})
            </button>
          ) : null}
          {record.actionable ? (
            <button
              type="button"
              className="artifact-surface__btn artifact-surface__btn--primary"
              onClick={handleProceed}
            >
              Proceed
              <ArrowRight size={13} aria-hidden="true" />
            </button>
          ) : null}
        </footer>
      ) : null}
    </div>
  );
}

export default ArtifactSurface;
