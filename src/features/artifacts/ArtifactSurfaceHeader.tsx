import {
  Check,
  Copy,
  FileText,
  GitCompareArrows,
  Globe,
  Maximize2,
  X,
} from "../../ui/leanIcons";
import { Download, Workflow } from "../../ui/leanIconNodesLazy";
import {
  EDITORIAL_ZOOM_STEPS,
  type ArtifactHeadingEntry,
} from "./artifactEditorialHelpers";
import { ArtifactTocPopover } from "./ArtifactTocPopover";
import type { ArtifactKind, ArtifactRecord } from "./types";

const KIND_META: Record<
  ArtifactKind,
  { label: string; Icon: typeof FileText }
> = {
  markdown: { label: "Document", Icon: FileText },
  diagram: { label: "Diagram", Icon: Workflow },
  html: { label: "Interactive HTML", Icon: Globe },
};

export type ArtifactViewMode = "preview" | "code" | "edit";

export function ArtifactSurfaceHeader({
  record,
  showDiff,
  viewMode = "preview",
  copied,
  maximized,
  liveWriting = false,
  liveHarnessLabel = null,
  zoomPercent = 100,
  headings = [],
  onSelectVersion,
  onToggleDiff,
  onChangeViewMode,
  onChangeZoom,
  onSelectHeading,
  onCopy,
  onDownload,
  onToggleFullView,
  onClose,
}: {
  record: ArtifactRecord;
  showDiff: boolean;
  viewMode?: ArtifactViewMode;
  copied: boolean;
  maximized: boolean;
  liveWriting?: boolean;
  liveHarnessLabel?: string | null;
  zoomPercent?: number;
  headings?: readonly ArtifactHeadingEntry[];
  onSelectVersion: (version: number | null) => void;
  onToggleDiff: () => void;
  onChangeViewMode?: (mode: ArtifactViewMode) => void;
  onChangeZoom?: (percent: number) => void;
  onSelectHeading?: (headingId: string) => void;
  onCopy: () => void;
  onDownload: () => void;
  onToggleFullView?: () => void;
  onClose?: () => void;
}) {
  const meta = KIND_META[record.kind];
  const KindIcon = meta.Icon;
  const isMarkdownPreview =
    record.kind === "markdown" && !showDiff && viewMode === "preview";
  const zoomIndex = EDITORIAL_ZOOM_STEPS.indexOf(
    zoomPercent as (typeof EDITORIAL_ZOOM_STEPS)[number],
  );
  const stepZoom = (delta: -1 | 1) => {
    if (!onChangeZoom) return;
    const base = zoomIndex >= 0 ? zoomIndex : 2;
    const next = Math.min(
      EDITORIAL_ZOOM_STEPS.length - 1,
      Math.max(0, base + delta),
    );
    onChangeZoom(EDITORIAL_ZOOM_STEPS[next]);
  };

  return (
    <header className="artifact-surface__header">
      <div className="artifact-surface__identity">
        <span className="artifact-surface__badge" title={meta.label}>
          <KindIcon size={13} aria-hidden="true" />
          <span className="artifact-surface__badge-label">{meta.label}</span>
        </span>
        <h2 className="artifact-surface__title" title={record.title}>
          {record.title}
        </h2>
        {liveWriting ? (
          <span
            className="artifact-surface__live-pill"
            role="status"
            aria-live="polite"
          >
            <span className="artifact-surface__live-dot" aria-hidden="true" />
            {liveHarnessLabel ? `${liveHarnessLabel} writing…` : "Writing…"}
          </span>
        ) : null}
      </div>

      <div className="artifact-surface__controls">
        {onChangeViewMode ? (
          <div
            className="artifact-surface__segmented"
            role="group"
            aria-label="Artifact view mode"
          >
            {(
              [
                ["preview", "Preview"],
                ["code", "Code"],
                ...(record.kind === "markdown"
                  ? ([["edit", "Edit"]] as const)
                  : []),
              ] as const
            ).map(([mode, label]) => (
              <button
                key={mode}
                type="button"
                className="artifact-surface__btn artifact-surface__btn--segment"
                aria-pressed={!showDiff && viewMode === mode}
                onClick={() => onChangeViewMode(mode)}
              >
                {label}
              </button>
            ))}
          </div>
        ) : null}

        {isMarkdownPreview && onChangeZoom ? (
          <div
            className="artifact-surface__zoom"
            role="group"
            aria-label="Document zoom"
          >
            <button
              type="button"
              className="artifact-surface__btn artifact-surface__btn--compact"
              aria-label="Zoom out"
              disabled={zoomPercent <= EDITORIAL_ZOOM_STEPS[0]}
              onClick={() => stepZoom(-1)}
            >
              −
            </button>
            <button
              type="button"
              className="artifact-surface__btn artifact-surface__btn--zoom-value"
              aria-label={`Zoom ${zoomPercent}%, click to reset`}
              title="Reset zoom to 100%"
              onClick={() => onChangeZoom(100)}
            >
              {zoomPercent}%
            </button>
            <button
              type="button"
              className="artifact-surface__btn artifact-surface__btn--compact"
              aria-label="Zoom in"
              disabled={
                zoomPercent >=
                EDITORIAL_ZOOM_STEPS[EDITORIAL_ZOOM_STEPS.length - 1]
              }
              onClick={() => stepZoom(1)}
            >
              +
            </button>
          </div>
        ) : null}

        {isMarkdownPreview && onSelectHeading && headings.length > 0 ? (
          <ArtifactTocPopover
            headings={headings}
            onSelectHeading={onSelectHeading}
          />
        ) : null}

        {record.versions.length > 0 ? (
          <select
            aria-label="Artifact version"
            className="artifact-surface__select"
            value={record.requestedVersion}
            onChange={(event) => {
              const next = Number.parseInt(event.target.value, 10);
              onSelectVersion(next === record.version ? null : next);
            }}
          >
            {record.versions.map((ver) => (
              <option key={ver.version} value={ver.version}>
                v{ver.version}
                {ver.version === record.version ? " (latest)" : ""}
              </option>
            ))}
          </select>
        ) : null}

        <button
          type="button"
          className="artifact-surface__btn"
          aria-pressed={showDiff}
          disabled={record.requestedVersion <= 1}
          onClick={onToggleDiff}
          title="Compare with previous version"
        >
          <GitCompareArrows size={13} aria-hidden="true" />
          Diff
        </button>

        <button
          type="button"
          className="artifact-surface__btn"
          onClick={onCopy}
          aria-label="Copy artifact source"
        >
          {copied ? (
            <Check size={13} aria-hidden="true" />
          ) : (
            <Copy size={13} aria-hidden="true" />
          )}
          {copied ? "Copied" : "Copy"}
        </button>

        <button
          type="button"
          className="artifact-surface__btn"
          onClick={onDownload}
          aria-label="Download artifact"
        >
          <Download size={13} aria-hidden="true" />
          Download
        </button>

        {onToggleFullView ? (
          <button
            type="button"
            className="artifact-surface__btn artifact-surface__btn--icon"
            aria-pressed={maximized}
            aria-label={maximized ? "Exit full view" : "Full view"}
            onClick={onToggleFullView}
          >
            <Maximize2 size={13} aria-hidden="true" />
          </button>
        ) : null}

        {onClose ? (
          <button
            type="button"
            className="artifact-surface__btn artifact-surface__btn--icon"
            aria-label="Close artifact"
            title="Close artifact"
            onClick={onClose}
          >
            <X size={13} aria-hidden="true" />
          </button>
        ) : null}
      </div>
    </header>
  );
}
