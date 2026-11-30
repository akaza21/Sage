import {
  Check,
  Copy,
  FileText,
  GitCompareArrows,
  Globe,
  Maximize2,
} from "../../ui/leanIcons";
import { Download, Workflow } from "../../ui/leanIconNodesLazy";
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
  onSelectVersion,
  onToggleDiff,
  onChangeViewMode,
  onCopy,
  onDownload,
  onToggleFullView,
}: {
  record: ArtifactRecord;
  showDiff: boolean;
  viewMode?: ArtifactViewMode;
  copied: boolean;
  maximized: boolean;
  onSelectVersion: (version: number | null) => void;
  onToggleDiff: () => void;
  onChangeViewMode?: (mode: ArtifactViewMode) => void;
  onCopy: () => void;
  onDownload: () => void;
  onToggleFullView?: () => void;
}) {
  const meta = KIND_META[record.kind];
  const KindIcon = meta.Icon;

  return (
    <header className="artifact-surface__header">
      <div className="artifact-surface__identity">
        <span className="artifact-surface__badge">
          <KindIcon size={13} aria-hidden="true" />
          {meta.label}
        </span>
        <h2 className="artifact-surface__title" title={record.title}>
          {record.title}
        </h2>
      </div>

      <div className="artifact-surface__controls">
        {onChangeViewMode ? (
          <div
            className="artifact-surface__controls"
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
                className="artifact-surface__btn"
                aria-pressed={!showDiff && viewMode === mode}
                onClick={() => onChangeViewMode(mode)}
              >
                {label}
              </button>
            ))}
          </div>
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
            className="artifact-surface__btn"
            aria-pressed={maximized}
            aria-label={maximized ? "Exit full view" : "Full view"}
            onClick={onToggleFullView}
          >
            <Maximize2 size={13} aria-hidden="true" />
          </button>
        ) : null}
      </div>
    </header>
  );
}
