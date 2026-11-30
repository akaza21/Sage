import { lazy, Suspense } from "react";
import { ArrowRight } from "../../ui/leanIcons";
import { ArtifactDiagramView } from "./ArtifactDiagramView";
import { ArtifactDiffView } from "./ArtifactDiffView";
import { ArtifactMarkdownView } from "./ArtifactMarkdownView";
import { ArtifactSourcePane } from "./ArtifactSourcePane";
import {
  ArtifactSurfaceHeader,
  type ArtifactViewMode,
} from "./ArtifactSurfaceHeader";
import { useArtifactSurfaceState } from "./useArtifactSurfaceState";
import "./artifact-surface.css";

const ArtifactHtmlView = lazy(() => import("./ArtifactHtmlView"));

export { ArtifactsListView } from "./ArtifactsListView";
export interface ArtifactSurfaceProps {
  projectId: string;
  chatId: string;
  artifactId: string;
  maximized?: boolean;
  onToggleFullView?: () => void;
  onRestorePane?: () => void;
}

export function ArtifactSurface({
  projectId,
  chatId,
  artifactId,
  maximized = false,
  onToggleFullView,
  onRestorePane,
}: ArtifactSurfaceProps) {
  const s = useArtifactSurfaceState({
    projectId,
    chatId,
    artifactId,
    onRestorePane,
  });

  if (s.loading && !s.record) {
    return (
      <div className="artifact-surface artifact-surface--empty">
        <p role="status" className="artifact-surface__loading">
          Loading artifact…
        </p>
      </div>
    );
  }

  if (s.error && !s.record) {
    return (
      <div className="artifact-surface artifact-surface--empty">
        <p role="alert" className="artifact-surface__error">
          {s.error}
        </p>
      </div>
    );
  }

  const record = s.record;
  if (!record) return null;

  const activeMode: ArtifactViewMode =
    record.kind !== "markdown" && s.viewMode === "edit" ? "code" : s.viewMode;
  const unresolvedCount = record.unresolvedAnnotations.length;
  const hasFooter = unresolvedCount > 0 || record.actionable;
  const diffPending =
    s.showDiff && record.requestedVersion > 1 && !s.previousRecord;
  const diffReady =
    s.showDiff && record.requestedVersion > 1 && Boolean(s.previousRecord);
  const sourceMode = !diffReady && activeMode !== "preview" ? activeMode : null;

  return (
    <div className="artifact-surface" data-artifact-kind={record.kind}>
      <ArtifactSurfaceHeader
        record={record}
        showDiff={s.showDiff}
        viewMode={activeMode}
        copied={s.copied}
        maximized={maximized}
        onSelectVersion={s.setSelectedVersion}
        onToggleDiff={s.toggleDiff}
        onChangeViewMode={s.setViewMode}
        onCopy={s.handleCopy}
        onDownload={s.handleDownload}
        onToggleFullView={onToggleFullView}
      />

      {s.error ? (
        <p role="alert" className="artifact-surface__error-banner">
          {s.error}
        </p>
      ) : null}

      <div className="artifact-surface__body">
        {diffPending ? (
          <p role="status" className="artifact-surface__loading">
            Loading version diff…
          </p>
        ) : diffReady && s.previousRecord ? (
          <ArtifactDiffView
            previousVersion={s.previousRecord.requestedVersion}
            currentVersion={record.requestedVersion}
            previousContent={s.previousRecord.content}
            currentContent={record.content}
          />
        ) : sourceMode ? (
          <ArtifactSourcePane
            key={`${s.targetKey}:${record.requestedVersion}:${sourceMode}`}
            mode={sourceMode}
            kind={record.kind}
            content={record.content}
            saving={s.savingEdit}
            error={s.error}
            onSaveMarkdown={s.handleSaveEdit}
            onCancelEdit={() => s.setViewMode("preview")}
          />
        ) : record.kind === "html" ? (
          <Suspense
            fallback={
              <p role="status" className="artifact-surface__loading">
                Loading…
              </p>
            }
          >
            <ArtifactHtmlView html={record.content} title={record.title} />
          </Suspense>
        ) : record.kind === "markdown" ? (
          <ArtifactMarkdownView
            artifact={record}
            busyAnnotationId={s.busyAnnotationId}
            onCreateAnnotation={s.handleCreateAnnotation}
            onToggleAttachAnnotation={s.handleToggleAttach}
            onResolveAnnotation={s.handleResolveAnnotation}
            onDeleteAnnotation={s.handleDeleteAnnotation}
            onSubmitReview={s.submitReview}
            onQuickAction={s.handleQuickAction}
          />
        ) : (
          <ArtifactDiagramView source={record.content} title={record.title} />
        )}
      </div>

      {hasFooter ? (
        <footer className="artifact-surface__footer">
          {unresolvedCount > 0 ? (
            <button
              type="button"
              className="artifact-surface__btn artifact-surface__btn--primary"
              onClick={s.submitReview}
            >
              Submit Review ({unresolvedCount})
            </button>
          ) : null}
          {record.actionable ? (
            <button
              type="button"
              className="artifact-surface__btn artifact-surface__btn--primary"
              onClick={s.handleProceed}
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
