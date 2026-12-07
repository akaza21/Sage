import { Check, ChevronRight, Copy, FileDiff, Lock } from "../../ui/leanIcons";
import { ChevronLeft, SquareArrowOutUpRight } from "../../ui/leanIconNodesLazy";
import { useEffect, useState } from "react";

import type { AcpChatPage } from "../../domain/acp/acpProjection";
import type { WorkbenchTab } from "../../domain/workbench";
import { FileKindIcon } from "../../features/files/explorer/FileKindIcon";
import { artifactChipStatsForTab } from "./artifactChipStats";

export function AgentArtifactHeader({
  tab,
  admitted: _admitted,
  page,
  position,
  total,
  onStep,
  onOpenInEditor,
}: {
  tab: WorkbenchTab;
  admitted: boolean;
  page: AcpChatPage | null;
  position: number;
  total: number;
  onStep: (direction: -1 | 1) => void;
  onOpenInEditor: () => void;
}) {
  const [copyState, setCopyState] = useState<"idle" | "copied" | "error">(
    "idle",
  );
  const [copyFeedbackRevision, setCopyFeedbackRevision] = useState(0);
  useEffect(() => {
    if (copyState === "idle") return;
    const timeout = window.setTimeout(() => setCopyState("idle"), 2_000);
    return () => window.clearTimeout(timeout);
  }, [copyState, copyFeedbackRevision]);

  const path = tab.resource?.relativePath ?? tab.title;
  const stats = artifactChipStatsForTab(tab, page);
  const canStep = position >= 0 && total > 1;
  const copyLabel =
    copyState === "copied"
      ? "Path copied"
      : copyState === "error"
        ? "Could not copy path"
        : "Copy path";

  async function copyPath() {
    try {
      await navigator.clipboard.writeText(path);
      setCopyState("copied");
      setCopyFeedbackRevision((revision) => revision + 1);
    } catch {
      setCopyState("error");
      setCopyFeedbackRevision((revision) => revision + 1);
    }
  }

  return (
    <header className="agent-artifact-header">
      <div className="agent-artifact-header__identity">
        {tab.kind === "file" ? (
          <FileKindIcon path={path} size={14} />
        ) : (
          <FileDiff size={14} strokeWidth={1.8} aria-hidden="true" />
        )}
        <code className="agent-artifact-header__path" title={path}>
          {path}
        </code>
        <span
          className="agent-artifact-header__readonly"
          title="Read-only preview · Open in Editor to edit"
          aria-label="Read-only preview"
        >
          <Lock size={12} aria-hidden="true" />
        </span>
      </div>

      <div className="agent-artifact-header__actions">
        {stats?.additionsLabel ? (
          <span className="agent-artifact-header__additions">
            {stats.additionsLabel}
          </span>
        ) : null}
        {stats?.deletionsLabel ? (
          <span className="agent-artifact-header__deletions">
            {stats.deletionsLabel}
          </span>
        ) : null}
        <button
          className="agent-artifact-header__copy"
          type="button"
          aria-label={copyLabel}
          title={copyLabel}
          onClick={() => void copyPath()}
        >
          {copyState === "copied" ? (
            <Check size={14} aria-hidden="true" />
          ) : (
            <Copy size={14} aria-hidden="true" />
          )}
        </button>
        {canStep ? (
          <div className="agent-artifact-header__stepper">
            <button
              type="button"
              aria-label="Previous artifact"
              title="Previous artifact"
              disabled={position === 0}
              onClick={() => onStep(-1)}
            >
              <ChevronLeft size={14} aria-hidden="true" />
            </button>
            <span aria-live="polite" aria-atomic="true">
              {`${position + 1}/${total}`}
            </span>
            <button
              type="button"
              aria-label="Next artifact"
              title="Next artifact"
              disabled={position === total - 1}
              onClick={() => onStep(1)}
            >
              <ChevronRight size={14} aria-hidden="true" />
            </button>
          </div>
        ) : null}
        <button
          className="button button--compact agent-artifact-header__editor"
          type="button"
          aria-label="Open in Editor"
          title="Open in Editor"
          onClick={onOpenInEditor}
        >
          <SquareArrowOutUpRight size={14} aria-hidden="true" />
          <span className="agent-artifact-header__editor-label">
            Open in Editor
          </span>
        </button>
      </div>
    </header>
  );
}
