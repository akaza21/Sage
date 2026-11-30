import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useWorkbenchStore } from "../../app/store";
import { isArtifactAnnotation } from "../../domain/artifactAnnotationContext";
import { truncateUtf8 } from "../../domain/text";
import type { ResourceRef } from "../../domain/workbench";
import { acpDesktop } from "../../services/acpDesktop";
import { AlertTriangle, Info, ShieldCheck, Sparkles } from "../../ui/leanIcons";
import { useChatArtifacts } from "../../workbench/chatArtifactsStore";
import { openAgentPaneView } from "../../workbench/agentPaneViewOpen";
import { MarkdownBlocks } from "../files/MarkdownBlocks";
import {
  renderMarkdownPreview,
  type MarkdownPreviewBlock,
} from "../files/markdownPreview";
import { ArtifactAnnotationPanel } from "./ArtifactAnnotationPanel";
import { ArtifactDiagramView } from "./ArtifactDiagramView";
import {
  ArtifactCodeBlock,
  ArtifactSelectionPopover,
  type PendingSelection,
} from "./ArtifactSelectionPopover";
import {
  computeSelectionAnchor,
  findQuoteRange,
  registerArtifactHighlights,
  resolveAlertBlock,
  sliceAlertDocument,
  sliceMarkdownDocument,
  type AlertKind,
} from "./artifactAnchor";
import {
  MAX_ARTIFACT_ANNOTATION_QUOTE_BYTES,
  type ArtifactAnnotation,
  type ArtifactRecord,
} from "./types";

const ALERT_ICONS: Record<AlertKind, typeof Info> = {
  note: Info,
  tip: Sparkles,
  important: ShieldCheck,
  warning: AlertTriangle,
  caution: AlertTriangle,
};

interface ArtifactMarkdownViewProps {
  artifact: ArtifactRecord;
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

  const [pendingSelection, setPendingSelection] =
    useState<PendingSelection | null>(null);
  const [activeAnnotationId, setActiveAnnotationId] = useState<string | null>(
    null,
  );

  const chatArtifacts = useChatArtifacts(artifact.chatId);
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

  const parsedDoc = useMemo(
    () => renderMarkdownPreview(artifact.content),
    [artifact.content],
  );

  const [resolvedLinks, setResolvedLinks] = useState<{
    document: typeof parsedDoc;
    projectId: string;
    links: ({ resource: ResourceRef; lineNumber: number | null } | null)[];
  } | null>(null);

  useEffect(() => {
    let active = true;
    if (!artifact.projectId || parsedDoc.fileLinks.length === 0) {
      return;
    }
    void Promise.all(
      parsedDoc.fileLinks.map((link) =>
        link.destination.startsWith("artifact:")
          ? Promise.resolve(null)
          : acpDesktop
              .resolveChatFileReference(artifact.projectId, link.destination)
              .catch(() => null),
      ),
    ).then((links) => {
      if (active) {
        setResolvedLinks({
          document: parsedDoc,
          projectId: artifact.projectId,
          links,
        });
      }
    });
    return () => {
      active = false;
    };
  }, [artifact.projectId, parsedDoc]);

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

  const handleOpenLink = useCallback(
    (index: number) => {
      const link = parsedDoc.fileLinks[index];
      if (!link) return;
      if (link.destination.startsWith("artifact:")) {
        const targetId = link.destination.slice("artifact:".length).trim();
        const match = chatArtifacts.find(
          (item) => item.id === targetId || item.title === targetId,
        );
        if (match) {
          openAgentPaneView(
            {
              chatId: artifact.chatId,
              kind: "artifact",
              title: match.title,
              source: match.id,
            },
            match.id,
          );
        }
        return;
      }
      const hit =
        resolvedLinks?.document === parsedDoc &&
        resolvedLinks.projectId === artifact.projectId
          ? resolvedLinks.links[index]
          : null;
      if (!hit) return;
      const store = useWorkbenchStore.getState();
      void store.openFile(hit.resource).then(() => {
        if (hit.lineNumber === null) return;
        const latest = useWorkbenchStore.getState();
        void latest.openFileLocation({
          projectId: artifact.projectId,
          transitionEpoch: latest.nativeTransitionEpoch,
          resource: hit.resource,
          lineNumber: hit.lineNumber,
          columnNumber: 1,
          selection: { kind: "caret" },
        });
      });
    },
    [
      artifact.chatId,
      artifact.projectId,
      chatArtifacts,
      parsedDoc,
      resolvedLinks,
    ],
  );

  const renderLink = useCallback(
    (index: number) => {
      const link = parsedDoc.fileLinks[index];
      if (!link) return null;
      const resolved =
        resolvedLinks?.document === parsedDoc &&
        resolvedLinks.projectId === artifact.projectId
          ? resolvedLinks.links[index]
          : null;
      const isArtifactRef = link.destination.startsWith("artifact:");
      if (!resolved && !isArtifactRef) return link.label;
      return (
        <button
          type="button"
          className="artifact-inline-link"
          onClick={() => handleOpenLink(index)}
        >
          {link.label}
        </button>
      );
    },
    [artifact.projectId, handleOpenLink, parsedDoc, resolvedLinks],
  );

  const captureSelection = useCallback(() => {
    const root = articleRef.current;
    const container = containerRef.current;
    if (!root || !container || typeof window.getSelection !== "function")
      return;
    const selection = window.getSelection();
    if (!selection || selection.rangeCount === 0 || selection.isCollapsed) {
      return;
    }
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

  const sections = useMemo(() => {
    const out: {
      key: string;
      alert: ReturnType<typeof resolveAlertBlock>;
      alertIndex: number;
      blocks: MarkdownPreviewBlock[];
      indices: number[];
    }[] = [];
    let batchBlocks: MarkdownPreviewBlock[] = [];
    let batchIndices: number[] = [];

    const flush = () => {
      if (batchBlocks.length === 0) return;
      out.push({
        key: `slice-${batchIndices[0]}`,
        alert: null,
        alertIndex: -1,
        blocks: batchBlocks,
        indices: batchIndices,
      });
      batchBlocks = [];
      batchIndices = [];
    };

    parsedDoc.blocks.forEach((block, index) => {
      const alert = resolveAlertBlock(block);
      if (alert) {
        flush();
        out.push({
          key: `alert-${index}`,
          alert,
          alertIndex: index,
          blocks: [],
          indices: [index],
        });
      } else {
        batchBlocks.push(block);
        batchIndices.push(index);
      }
    });
    flush();
    return out;
  }, [parsedDoc.blocks]);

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

  return (
    <div
      ref={containerRef}
      className="artifact-markdown"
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
        className="artifact-markdown__article"
        aria-label={artifact.title}
        onMouseUp={captureSelection}
        onKeyUp={captureSelection}
      >
        {sections.map((section) => {
          if (section.alert) {
            const Icon = ALERT_ICONS[section.alert.kind];
            const alertDoc = sliceAlertDocument(
              parsedDoc,
              section.alertIndex,
              section.alert,
            );
            return (
              <aside
                key={section.key}
                className={`artifact-alert artifact-alert--${section.alert.kind}`}
                aria-label={section.alert.label}
              >
                <div className="artifact-alert__title">
                  <Icon size={14} aria-hidden="true" />
                  <span>{section.alert.label}</span>
                </div>
                <MarkdownBlocks
                  document={alertDoc}
                  renderLink={renderLink}
                  renderCode={renderMarkdownCode}
                />
              </aside>
            );
          }

          const subDoc = sliceMarkdownDocument(
            parsedDoc,
            section.blocks,
            section.indices,
          );
          return (
            <MarkdownBlocks
              key={section.key}
              document={subDoc}
              renderLink={renderLink}
              renderCode={renderMarkdownCode}
            />
          );
        })}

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
