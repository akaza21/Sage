import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import { useWorkbenchStore } from "../../app/store";
import { isArtifactAnnotation } from "../../domain/artifactAnnotationContext";
import { truncateUtf8 } from "../../domain/text";
import type {
  MarkdownPreviewBlock,
  MarkdownPreviewDocument,
} from "../files/markdownPreview";
import { ArtifactAnnotationPanel } from "./ArtifactAnnotationPanel";
import { ArtifactDiagramView } from "./ArtifactDiagramView";
import { ArtifactEditorialBlocks } from "./ArtifactEditorialBlocks";
import {
  ArtifactCodeBlock,
  ArtifactSelectionPopover,
  type PendingSelection,
} from "./ArtifactSelectionPopover";
import {
  computeSelectionAnchor,
  findQuoteRange,
  registerArtifactHighlights,
} from "./artifactAnchor";
import {
  formatEditorialDate,
  normalizeHarnessTone,
  resolveActiveBlockIndex,
} from "./artifactEditorialHelpers";
import type { ArtifactLiveState } from "./artifactLiveTypes";
import { useArtifactMarkdownLinks } from "./artifactMarkdownHelpers";
import {
  MAX_ARTIFACT_ANNOTATION_QUOTE_BYTES,
  type ArtifactAnnotation,
  type ArtifactRecord,
} from "./types";

interface ArtifactMarkdownViewProps {
  artifact: ArtifactRecord;
  parsedDoc: MarkdownPreviewDocument;
  liveState: ArtifactLiveState | null;
  zoomPercent: number;
  jumpHeadingRequest: { id: string; seq: number } | null;
  busyAnnotationId: string | null;
  onCreateAnnotation: (input: {
    quote: string;
    anchor: string;
    comment: string;
    version: number;
  }) => Promise<boolean>;
  onToggleAttachAnnotation: (annotation: ArtifactAnnotation) => void;
  onResolveAnnotation: (annotationId: string, resolved: boolean) => void;
  onDeleteAnnotation: (annotationId: string) => void;
  onSubmitReview: () => void;
  onQuickAction?: (prompt: string) => void;
}

export function ArtifactMarkdownView({
  artifact,
  parsedDoc,
  liveState,
  zoomPercent,
  jumpHeadingRequest,
  busyAnnotationId,
  onCreateAnnotation,
  onToggleAttachAnnotation,
  onResolveAnnotation,
  onDeleteAnnotation,
  onSubmitReview,
  onQuickAction,
}: ArtifactMarkdownViewProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const articleRef = useRef<HTMLElement>(null);
  const popoverRef = useRef<HTMLDivElement>(null);
  const userScrolledUpRef = useRef(false);

  const [pendingSelection, setPendingSelection] =
    useState<PendingSelection | null>(null);
  const [activeAnnotationId, setActiveAnnotationId] = useState<string | null>(
    null,
  );

  const attachedContext = useWorkbenchStore(
    (state) => state.chatUiById[artifact.chatId]?.attachedContext,
  );
  const attachedIds = useMemo(() => {
    const ids = new Set<string>();
    for (const ctx of attachedContext ?? []) {
      if (isArtifactAnnotation(ctx) && ctx.artifactId === artifact.id) {
        ids.add(ctx.annotationId);
      }
    }
    return ids;
  }, [attachedContext, artifact.id]);

  const renderLink = useArtifactMarkdownLinks(
    artifact.projectId,
    artifact.chatId,
    parsedDoc,
  );

  useEffect(() => {
    const root = articleRef.current;
    if (!root) return;
    const ranges: Range[] = [];
    for (const item of artifact.unresolvedAnnotations) {
      const match = findQuoteRange(root, item.quote, item.anchor);
      if (match) ranges.push(match);
    }
    return registerArtifactHighlights("sage-artifact-annotation", ranges);
  }, [artifact.id, artifact.content, artifact.unresolvedAnnotations]);

  useEffect(() => {
    const scrollParent = containerRef.current?.closest(
      ".artifact-surface__body",
    );
    if (!(scrollParent instanceof HTMLElement)) return;
    const onScroll = () => {
      const gap =
        scrollParent.scrollHeight -
        scrollParent.scrollTop -
        scrollParent.clientHeight;
      userScrolledUpRef.current = gap > 96;
    };
    scrollParent.addEventListener("scroll", onScroll, { passive: true });
    return () => scrollParent.removeEventListener("scroll", onScroll);
  }, []);

  useEffect(() => {
    if (!jumpHeadingRequest) return;
    const root = articleRef.current;
    if (!root) return;
    const target = root.querySelector(
      `[data-artifact-heading-id="${CSS.escape(jumpHeadingRequest.id)}"]`,
    );
    if (target instanceof HTMLElement) {
      target.scrollIntoView?.({ block: "start", behavior: "smooth" });
    }
  }, [jumpHeadingRequest]);

  const activeBlockIndex = useMemo(
    () =>
      liveState && (liveState.streaming || liveState.activeBlockText)
        ? resolveActiveBlockIndex(
            parsedDoc.blocks,
            liveState.activeBlockText,
            liveState.streaming,
          )
        : null,
    [liveState, parsedDoc.blocks],
  );

  useEffect(() => {
    if (activeBlockIndex === null || userScrolledUpRef.current) return;
    const target = articleRef.current?.querySelector(
      '[data-active-live-block="true"]',
    );
    if (target instanceof HTMLElement) {
      target.scrollIntoView?.({ block: "nearest", behavior: "smooth" });
    }
  }, [activeBlockIndex, liveState?.updatedAt]);

  const captureSelection = useCallback(() => {
    const root = articleRef.current;
    const container = containerRef.current;
    if (!root || !container || typeof window.getSelection !== "function")
      return;
    const selection = window.getSelection();
    if (!selection || selection.rangeCount === 0 || selection.isCollapsed)
      return;
    const range = selection.getRangeAt(0);
    if (!root.contains(range.commonAncestorContainer)) return;
    const text = selection.toString().trim();
    if (!text) return;

    const quote = truncateUtf8(text, MAX_ARTIFACT_ANNOTATION_QUOTE_BYTES);
    const anchor = computeSelectionAnchor(root, range);
    const rect = range.getBoundingClientRect();
    const hostRect = container.getBoundingClientRect();
    const top = Math.max(
      8,
      rect.bottom - hostRect.top + container.scrollTop + 6,
    );
    const left = Math.max(
      8,
      Math.min(rect.left - hostRect.left, Math.max(8, hostRect.width - 260)),
    );
    setPendingSelection({ quote, anchor, top, left });
  }, []);

  const handleJumpToAnnotation = useCallback((item: ArtifactAnnotation) => {
    setActiveAnnotationId(item.id);
    const root = articleRef.current;
    if (!root) return;
    const range = findQuoteRange(root, item.quote, item.anchor);
    const target =
      range?.startContainer instanceof Element
        ? range.startContainer
        : range?.startContainer.parentElement;
    target?.scrollIntoView?.({ block: "center", behavior: "smooth" });
  }, []);

  const renderMarkdownCode = useCallback(
    (block: Extract<MarkdownPreviewBlock, { kind: "code" }>) =>
      block.language.toLowerCase() === "mermaid" ? (
        <ArtifactDiagramView
          title={`${artifact.title} diagram`}
          source={block.text}
        />
      ) : (
        <ArtifactCodeBlock language={block.language} text={block.text} />
      ),
    [artifact.title],
  );

  const dateLabel = formatEditorialDate(
    artifact.updatedAt || artifact.createdAt,
  );
  const harnessLabel = liveState?.harnessLabel ?? null;
  const firstBlock = parsedDoc.blocks[0];
  const startsWithSameH1 =
    firstBlock?.kind === "heading" &&
    firstBlock.level === 1 &&
    firstBlock.text.trim().toLowerCase() ===
      artifact.title.trim().toLowerCase();
  const zoomStyle = {
    "--artifact-zoom": String(zoomPercent / 100),
  } as CSSProperties;

  return (
    <div
      ref={containerRef}
      className="artifact-markdown artifact-editorial"
      onMouseDown={(event) => {
        if (
          pendingSelection &&
          popoverRef.current &&
          !popoverRef.current.contains(event.target as Node)
        ) {
          setPendingSelection(null);
        }
      }}
    >
      <article
        ref={articleRef}
        className="artifact-markdown__article artifact-editorial__canvas"
        style={zoomStyle}
        aria-label={artifact.title}
        onMouseUp={captureSelection}
        onKeyUp={captureSelection}
      >
        <div className="artifact-editorial__masthead">
          {!startsWithSameH1 ? (
            <p className="artifact-editorial__doc-title">{artifact.title}</p>
          ) : null}
          <div className="artifact-editorial__meta">
            {dateLabel ? (
              <span className="artifact-editorial__meta-pill">{dateLabel}</span>
            ) : null}
            {harnessLabel ? (
              <span
                className="artifact-editorial__meta-pill artifact-editorial__meta-pill--harness"
                data-harness={normalizeHarnessTone(harnessLabel)}
              >
                {harnessLabel}
              </span>
            ) : null}
            <span className="artifact-editorial__meta-pill">
              v{artifact.requestedVersion}
            </span>
          </div>
        </div>

        <ArtifactEditorialBlocks
          parsedDoc={parsedDoc}
          activeBlockIndex={activeBlockIndex}
          activeKey={String(liveState?.updatedAt ?? 0)}
          harnessLabel={harnessLabel}
          streaming={Boolean(liveState?.streaming)}
          renderLink={renderLink}
          renderMarkdownCode={renderMarkdownCode}
        />

        {parsedDoc.truncated || parsedDoc.sourceLimitExceeded ? (
          <p className="artifact-status-note">
            Document preview was truncated cleanly to keep rendering bounded.
          </p>
        ) : null}
      </article>

      {pendingSelection ? (
        <ArtifactSelectionPopover
          key={`${pendingSelection.anchor}:${pendingSelection.quote}`}
          popoverRef={popoverRef}
          selection={pendingSelection}
          version={artifact.requestedVersion}
          artifactTitle={artifact.title}
          onCancel={() => setPendingSelection(null)}
          onSave={onCreateAnnotation}
          onQuickAction={onQuickAction}
        />
      ) : null}

      <ArtifactAnnotationPanel
        annotations={artifact.annotations}
        attachedAnnotationIds={attachedIds}
        activeAnnotationId={activeAnnotationId}
        busyAnnotationId={busyAnnotationId}
        onSelectAnnotation={handleJumpToAnnotation}
        onToggleAttach={onToggleAttachAnnotation}
        onResolveAnnotation={onResolveAnnotation}
        onDeleteAnnotation={onDeleteAnnotation}
        onSubmitReview={onSubmitReview}
      />
    </div>
  );
}
