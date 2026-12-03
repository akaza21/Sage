import {
  ChevronRight,
  PanelLeftClose,
  PanelLeftOpen,
  RefreshCw,
} from "../../ui/leanIcons";
import type { ChangesScope } from "./agentChanges";

function IconPrev() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="m15 18-6-6 6-6" />
    </svg>
  );
}

function IconOpenEditor() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M21 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h6" />
      <path d="m21 3-9 9" />
      <path d="M15 3h6v6" />
    </svg>
  );
}

export type ChangesViewMode = "single" | "stacked";
export type ChangesDiffStyle = "unified" | "split";

export interface ChangesScopeCounts {
  thisTurn: number;
  thisChat: number;
  unstaged: number;
  staged: number;
  allGit: number;
}

export function ChangesToolbar({
  scope,
  onScopeChange,
  counts,
  gitAvailable,
  totals,
  viewMode,
  onViewModeChange,
  effectiveDiffStyle,
  narrowPane,
  onDiffStyleChange,
  railOpen,
  onToggleRail,
  activeIndex,
  totalFiles,
  onStep,
  refreshing,
  onRefresh,
  canOpenInEditor,
  onOpenInEditor,
}: {
  scope: ChangesScope;
  onScopeChange: (scope: ChangesScope) => void;
  counts: ChangesScopeCounts;
  gitAvailable: boolean;
  totals: { additions: number; deletions: number } | null;
  viewMode: ChangesViewMode;
  onViewModeChange: (mode: ChangesViewMode) => void;
  effectiveDiffStyle: ChangesDiffStyle;
  narrowPane: boolean;
  onDiffStyleChange: (style: ChangesDiffStyle) => void;
  railOpen: boolean;
  onToggleRail: () => void;
  activeIndex: number;
  totalFiles: number;
  onStep: (delta: -1 | 1) => void;
  refreshing: boolean;
  onRefresh: () => void;
  canOpenInEditor: boolean;
  onOpenInEditor: () => void;
}) {
  const isGitScope = scope === "unstaged" || scope === "staged";
  const selectAllGit = () => {
    if (!gitAvailable) return;
    if (isGitScope) return;
    onScopeChange(
      counts.unstaged > 0 || counts.staged === 0 ? "unstaged" : "staged",
    );
  };

  return (
    <header className="changes-toolbar">
      <div className="changes-toolbar__row">
        <div
          className="changes-toolbar__segmented"
          role="group"
          aria-label="Changes scope"
        >
          <button
            type="button"
            className={`changes-toolbar__pill${scope === "thisTurn" ? " changes-toolbar__pill--active" : ""}`}
            aria-pressed={scope === "thisTurn"}
            onClick={() => onScopeChange("thisTurn")}
          >
            <span>This turn</span>
            <span className="changes-toolbar__count">{counts.thisTurn}</span>
          </button>
          <button
            type="button"
            className={`changes-toolbar__pill${scope === "thisChat" ? " changes-toolbar__pill--active" : ""}`}
            aria-pressed={scope === "thisChat"}
            onClick={() => onScopeChange("thisChat")}
          >
            <span>This chat</span>
            <span className="changes-toolbar__count">{counts.thisChat}</span>
          </button>
          <button
            type="button"
            className={`changes-toolbar__pill${isGitScope ? " changes-toolbar__pill--active" : ""}`}
            aria-pressed={isGitScope}
            disabled={!gitAvailable}
            title={!gitAvailable ? "Git unavailable" : "All Git changes"}
            onClick={selectAllGit}
          >
            <span>All Git</span>
            <span className="changes-toolbar__count">{counts.allGit}</span>
          </button>
        </div>

        {isGitScope ? (
          <div
            className="changes-toolbar__segmented changes-toolbar__segmented--sub"
            role="group"
            aria-label="Git status group"
          >
            <button
              type="button"
              className={`changes-toolbar__pill${scope === "unstaged" ? " changes-toolbar__pill--active" : ""}`}
              aria-pressed={scope === "unstaged"}
              onClick={() => onScopeChange("unstaged")}
            >
              <span>Unstaged</span>
              <span className="changes-toolbar__count">{counts.unstaged}</span>
            </button>
            <button
              type="button"
              className={`changes-toolbar__pill${scope === "staged" ? " changes-toolbar__pill--active" : ""}`}
              aria-pressed={scope === "staged"}
              onClick={() => onScopeChange("staged")}
            >
              <span>Staged</span>
              <span className="changes-toolbar__count">{counts.staged}</span>
            </button>
          </div>
        ) : null}

        <div className="changes-toolbar__actions">
          <button
            type="button"
            className="changes-toolbar__icon-btn"
            aria-label="Refresh changes"
            title="Refresh changes"
            disabled={refreshing}
            onClick={onRefresh}
          >
            <RefreshCw size={14} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="changes-toolbar__editor-btn"
            disabled={!canOpenInEditor}
            title="Open active review scope in Editor"
            onClick={onOpenInEditor}
          >
            <IconOpenEditor />
            <span>Open in Editor</span>
          </button>
        </div>
      </div>

      <div className="changes-toolbar__row changes-toolbar__row--controls">
        <button
          type="button"
          className={`changes-toolbar__icon-btn${railOpen ? " changes-toolbar__icon-btn--active" : ""}`}
          aria-label={railOpen ? "Hide file list" : "Show file list"}
          aria-expanded={railOpen}
          title={railOpen ? "Hide file list" : "Show file list"}
          onClick={onToggleRail}
        >
          {railOpen ? (
            <PanelLeftClose size={14} aria-hidden="true" />
          ) : (
            <PanelLeftOpen size={14} aria-hidden="true" />
          )}
        </button>

        <div
          className="changes-toolbar__stepper"
          role="group"
          aria-label="File navigation"
        >
          <button
            type="button"
            className="changes-toolbar__icon-btn"
            aria-label="Previous changed file"
            title="Previous changed file"
            disabled={totalFiles === 0 || activeIndex <= 0}
            onClick={() => onStep(-1)}
          >
            <IconPrev />
          </button>
          <span className="changes-toolbar__counter" aria-live="polite">
            {totalFiles > 0
              ? `${Math.max(1, activeIndex + 1)} of ${totalFiles}`
              : "0 of 0"}
          </span>
          <button
            type="button"
            className="changes-toolbar__icon-btn"
            aria-label="Next changed file"
            title="Next changed file"
            disabled={totalFiles === 0 || activeIndex >= totalFiles - 1}
            onClick={() => onStep(1)}
          >
            <ChevronRight size={14} aria-hidden="true" />
          </button>
        </div>

        {totals ? (
          <span className="diff-header__counts" aria-label="Total line changes">
            <span>+{totals.additions}</span>
            <span>−{totals.deletions}</span>
          </span>
        ) : null}

        <div className="changes-toolbar__toggles">
          <div
            className="changes-toolbar__segmented"
            role="group"
            aria-label="View mode"
          >
            <button
              type="button"
              className={`changes-toolbar__pill${viewMode === "single" ? " changes-toolbar__pill--active" : ""}`}
              aria-pressed={viewMode === "single"}
              onClick={() => onViewModeChange("single")}
            >
              Single
            </button>
            <button
              type="button"
              className={`changes-toolbar__pill${viewMode === "stacked" ? " changes-toolbar__pill--active" : ""}`}
              aria-pressed={viewMode === "stacked"}
              onClick={() => onViewModeChange("stacked")}
            >
              Stacked
            </button>
          </div>

          <div
            className="changes-toolbar__segmented"
            role="group"
            aria-label="Diff style"
          >
            <button
              type="button"
              className={`changes-toolbar__pill${effectiveDiffStyle === "unified" ? " changes-toolbar__pill--active" : ""}`}
              aria-pressed={effectiveDiffStyle === "unified"}
              onClick={() => onDiffStyleChange("unified")}
            >
              Unified
            </button>
            <button
              type="button"
              className={`changes-toolbar__pill${effectiveDiffStyle === "split" ? " changes-toolbar__pill--active" : ""}`}
              aria-pressed={effectiveDiffStyle === "split"}
              disabled={narrowPane}
              title={
                narrowPane
                  ? "Widen pane to 620px+ for Split diff"
                  : "Side-by-side split diff"
              }
              onClick={() => onDiffStyleChange("split")}
            >
              Split
            </button>
          </div>
        </div>
      </div>
    </header>
  );
}
