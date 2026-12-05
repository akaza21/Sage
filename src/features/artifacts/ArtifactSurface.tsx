import { lazy, Suspense, useMemo, useState } from "react";
import { ArrowRight } from "../../ui/leanIcons";
import { closeAgentPaneView } from "../../shared/state/agentPaneViews";
import { renderMarkdownPreview } from "../files/markdownPreview";
import { ArtifactDiagramView } from "./ArtifactDiagramView";
import { ArtifactDiffView } from "./ArtifactDiffView";
import { ArtifactMarkdownView } from "./ArtifactMarkdownView";
import { ArtifactSourcePane } from "./ArtifactSourcePane";
import {
  ArtifactSurfaceHeader,
  type ArtifactViewMode,
} from "./ArtifactSurfaceHeader";
import { extractMarkdownHeadings } from "./artifactEditorialHelpers";
import type { ArtifactRecord } from "./types";
import { useArtifactLive } from "./useArtifactLive";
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
  onClose?: () => void;
}

export function ArtifactSurface({
  projectId,
  chatId,
  artifactId,
  maximized = false,
  onToggleFullView,
  onRestorePane,
  onClose,
}: ArtifactSurfaceProps) {
  const s = useArtifactSurfaceState({
    projectId,
    chatId,
    artifactId,
    onRestorePane,
  });
  const rawLive = useArtifactLive(chatId, artifactId);
  const live =
    rawLive && s.record && rawLive.updatedAt < s.record.updatedAt
      ? null
      : rawLive;
  const [zoomPercent, setZoomPercent] = useState(100);
  const [jumpHeadingRequest, setJumpHeadingRequest] = useState<{
    id: string;
    seq: number;
  } | null>(null);

  const effectiveRecord = useMemo<ArtifactRecord | null>(() => {
    if (s.record) {
      if (
        live?.streaming &&
        typeof live.content === "string" &&
        live.content.length > 0 &&
        s.record.requestedVersion === s.record.version
      ) {
        return {
          ...s.record,
          title: live.title || s.record.title,
          summary: live.summary || s.record.summary,
          content: live.content,
          updatedAt: live.updatedAt,
        };
      }
      return s.record;
    }
    if (live && typeof live.content === "string") {
      return {
        id: artifactId,
        projectId,
        chatId,
        turnId: null,
        title: live.title || "Untitled Artifact",
        kind: live.kind || "markdown",
        summary: live.summary || "Writing…",
        actionable: false,
        version: 1,
        requestedVersion: 1,
        unresolvedAnnotationCount: 0,
        resolvedAnnotationCount: 0,
        createdAt: live.updatedAt,
        updatedAt: live.updatedAt,
        filePath: null,
        content: live.content,
        versions: [
          {
            version: 1,
            title: live.title || "Untitled Artifact",
            summary: live.summary || "Writing…",
            createdAt: live.updatedAt,
          },
        ],
        unresolvedAnnotations: [],
        annotations: [],
      };
    }
    return null;
  }, [artifactId, chatId, live, projectId, s.record]);

  const markdownContent =
    effectiveRecord?.kind === "markdown" ? effectiveRecord.content : null;

  const parsedMarkdown = useMemo(
    () =>
      markdownContent !== null ? renderMarkdownPreview(markdownContent) : null,
    [markdownContent],
  );

  const headings = useMemo(
    () =>
      parsedMarkdown ? extractMarkdownHeadings(parsedMarkdown.blocks) : [],
    [parsedMarkdown],
  );

  if (s.loading && !effectiveRecord) {
    return (
      <div className="artifact-surface artifact-surface--empty">
        <p role="status" className="artifact-surface__loading">
          Loading artifact…
        </p>
      </div>
    );
  }

  if (s.error && !effectiveRecord) {
    return (
      <div className="artifact-surface artifact-surface--empty">
        <p role="alert" className="artifact-surface__error">
          {s.error}
        </p>
      </div>
    );
  }

  if (!effectiveRecord) return null;

  const record = effectiveRecord;
  const activeMode: ArtifactViewMode =
    record.kind !== "markdown" && s.viewMode === "edit" ? "code" : s.viewMode;
  const unresolvedCount = record.unresolvedAnnotations.length;
  const hasFooter = unresolvedCount > 0 || record.actionable;
  const diffPending =
    s.showDiff && record.requestedVersion > 1 && !s.previousRecord;
  const diffReady =
    s.showDiff && record.requestedVersion > 1 && Boolean(s.previousRecord);
  const sourceMode = !diffReady && activeMode !== "preview" ? activeMode : null;
  const isLiveWriting = Boolean(live?.streaming);

  return (
    <div
      className="artifact-surface"
      data-artifact-kind={record.kind}
      data-artifact-live={isLiveWriting ? "true" : undefined}
    >
      <ArtifactSurfaceHeader
        record={record}
        showDiff={s.showDiff}
        viewMode={activeMode}
        copied={s.copied}
        maximized={maximized}
        liveWriting={isLiveWriting}
        liveHarnessLabel={live?.harnessLabel ?? null}
        zoomPercent={zoomPercent}
        headings={headings}
        onSelectVersion={s.setSelectedVersion}
        onToggleDiff={s.toggleDiff}
        onChangeViewMode={s.setViewMode}
        onChangeZoom={setZoomPercent}
        onSelectHeading={(id) =>
          setJumpHeadingRequest((prev) => ({ id, seq: (prev?.seq ?? 0) + 1 }))
        }
        onCopy={s.handleCopy}
        onDownload={s.handleDownload}
        onToggleFullView={onToggleFullView}
        onClose={
          onClose ??
          (() =>
            closeAgentPaneView(`${chatId}\u0000artifact\u0000${artifactId}`))
        }
      />

      {s.error && !(isLiveWriting && !s.record) ? (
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
            content={s.record?.content ?? record.content}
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
        ) : record.kind === "markdown" && parsedMarkdown ? (
          <ArtifactMarkdownView
            artifact={record}
            parsedDoc={parsedMarkdown}
            liveState={live}
            zoomPercent={zoomPercent}
            jumpHeadingRequest={jumpHeadingRequest}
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
