import { useId, useRef, useState } from "react";
import {
  Check,
  ChevronDown,
  ChevronRight,
  SlidersHorizontal,
  RefreshCw,
} from "../../ui/leanIcons";
import { ChevronLeft, SquareArrowOutUpRight } from "../../ui/leanIconNodesLazy";

import { MenuPopover } from "../../ui/MenuPopover";
import type { ChangesScope } from "./agentChanges";

export type ChangesViewMode = "single" | "stacked";
export type ChangesDiffStyle = "unified" | "split";

export interface ChangesScopeCounts {
  thisTurn: number;
  thisChat: number;
  unstaged: number;
  staged: number;
  allGit: number;
}

const SCOPE_LABELS: Record<ChangesScope, string> = {
  thisTurn: "This turn",
  thisChat: "This chat",
  unstaged: "All Git · Unstaged",
  staged: "All Git · Staged",
};

const SCOPE_SHORT: Record<ChangesScope, string> = {
  thisTurn: "This turn",
  thisChat: "This chat",
  unstaged: "Unstaged",
  staged: "Staged",
};

const SCOPE_NOTES: Record<ChangesScope, string> = {
  thisTurn: "Latest turn changes · Refresh to update",
  thisChat: "All edits across this chat · Refresh to update",
  unstaged: "Project Git changes · not attributed to this chat",
  staged: "Project Git changes · not attributed to this chat",
};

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
  const [scopeOpen, setScopeOpen] = useState(false);
  const [optionsOpen, setOptionsOpen] = useState(false);
  const scopeId = useId();
  const optionsId = useId();
  const scopeTrigger = useRef<HTMLButtonElement>(null);
  const optionsTrigger = useRef<HTMLButtonElement>(null);

  const scopeCount =
    scope === "thisTurn"
      ? counts.thisTurn
      : scope === "thisChat"
        ? counts.thisChat
        : scope === "unstaged"
          ? counts.unstaged
          : counts.staged;

  const chooseScope = (next: ChangesScope) => {
    setScopeOpen(false);
    onScopeChange(next);
  };

  return (
    <header className="changes-toolbar">
      <button
        ref={scopeTrigger}
        type="button"
        className="changes-toolbar__scope-trigger"
        aria-label={`Changes scope: ${SCOPE_LABELS[scope]} (${scopeCount})`}
        aria-haspopup="menu"
        aria-expanded={scopeOpen}
        aria-controls={scopeId}
        onClick={() => {
          setOptionsOpen(false);
          setScopeOpen((open) => !open);
        }}
      >
        <span className="changes-toolbar__scope-name">
          {SCOPE_SHORT[scope]}
        </span>
        <span className="changes-toolbar__scope-sep" aria-hidden="true">
          ·
        </span>
        <span className="changes-toolbar__count">{scopeCount}</span>
        <ChevronDown size={12} aria-hidden="true" />
      </button>

      <MenuPopover
        id={scopeId}
        open={scopeOpen}
        triggerRef={scopeTrigger}
        ariaLabel="Changes scope"
        onDismiss={() => setScopeOpen(false)}
      >
        {(
          [
            ["thisTurn", "This turn", counts.thisTurn, false],
            ["thisChat", "This chat", counts.thisChat, false],
          ] as const
        ).map(([id, label, count, disabled]) => (
          <button
            key={id}
            type="button"
            role="menuitemradio"
            aria-checked={scope === id}
            className="menu-item changes-toolbar__menu-item"
            disabled={disabled}
            onClick={() => chooseScope(id)}
          >
            <span className="changes-toolbar__menu-check" aria-hidden="true">
              {scope === id ? <Check size={13} /> : null}
            </span>
            <span className="changes-toolbar__menu-label">{label}</span>
            <span className="changes-toolbar__count">{count}</span>
          </button>
        ))}
        <div className="menu-separator" role="separator" />
        {(
          [
            ["unstaged", "All Git · Unstaged", counts.unstaged],
            ["staged", "All Git · Staged", counts.staged],
          ] as const
        ).map(([id, label, count]) => (
          <button
            key={id}
            type="button"
            role="menuitemradio"
            aria-checked={scope === id}
            className="menu-item changes-toolbar__menu-item"
            disabled={!gitAvailable}
            title={!gitAvailable ? "Git unavailable" : undefined}
            onClick={() => chooseScope(id)}
          >
            <span className="changes-toolbar__menu-check" aria-hidden="true">
              {scope === id ? <Check size={13} /> : null}
            </span>
            <span className="changes-toolbar__menu-label">{label}</span>
            <span className="changes-toolbar__count">{count}</span>
          </button>
        ))}
      </MenuPopover>

      {totalFiles > 0 ? (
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
            disabled={activeIndex <= 0}
            onClick={() => onStep(-1)}
          >
            <ChevronLeft size={14} aria-hidden="true" />
          </button>
          <span className="changes-toolbar__counter" aria-live="polite">
            {`${Math.max(1, activeIndex + 1)}/${totalFiles}`}
          </span>
          <button
            type="button"
            className="changes-toolbar__icon-btn"
            aria-label="Next changed file"
            title="Next changed file"
            disabled={activeIndex >= totalFiles - 1}
            onClick={() => onStep(1)}
          >
            <ChevronRight size={14} aria-hidden="true" />
          </button>
        </div>
      ) : null}

      <div className="changes-toolbar__actions">
        <button
          type="button"
          className="changes-toolbar__editor-btn"
          disabled={totalFiles === 0 || !canOpenInEditor}
          aria-label="Open in Editor"
          title="Open active review scope in Editor"
          onClick={onOpenInEditor}
        >
          <SquareArrowOutUpRight size={14} aria-hidden="true" />
          <span className="changes-toolbar__editor-label">Open in Editor</span>
        </button>

        <button
          ref={optionsTrigger}
          type="button"
          className={`changes-toolbar__icon-btn${optionsOpen ? " changes-toolbar__icon-btn--active" : ""}`}
          aria-label="View options"
          title="View options"
          aria-haspopup="menu"
          aria-expanded={optionsOpen}
          aria-controls={optionsId}
          onClick={() => {
            setScopeOpen(false);
            setOptionsOpen((open) => !open);
          }}
        >
          <SlidersHorizontal size={14} aria-hidden="true" />
        </button>
      </div>

      <MenuPopover
        id={optionsId}
        open={optionsOpen}
        triggerRef={optionsTrigger}
        ariaLabel="Changes view options"
        onDismiss={() => setOptionsOpen(false)}
      >
        <div className="menu-group-label">Layout</div>
        {(
          [
            ["single", "Single file"],
            ["stacked", "Stacked list"],
          ] as const
        ).map(([mode, label]) => (
          <button
            key={mode}
            type="button"
            role="menuitemradio"
            aria-checked={viewMode === mode}
            className="menu-item changes-toolbar__menu-item"
            onClick={() => {
              onViewModeChange(mode);
              setOptionsOpen(false);
            }}
          >
            <span className="changes-toolbar__menu-check" aria-hidden="true">
              {viewMode === mode ? <Check size={13} /> : null}
            </span>
            <span className="changes-toolbar__menu-label">{label}</span>
          </button>
        ))}

        <div className="menu-separator" role="separator" />
        <div className="menu-group-label">Diff style</div>
        <button
          type="button"
          role="menuitemradio"
          aria-checked={effectiveDiffStyle === "unified"}
          className="menu-item changes-toolbar__menu-item"
          onClick={() => {
            onDiffStyleChange("unified");
            setOptionsOpen(false);
          }}
        >
          <span className="changes-toolbar__menu-check" aria-hidden="true">
            {effectiveDiffStyle === "unified" ? <Check size={13} /> : null}
          </span>
          <span className="changes-toolbar__menu-label">Unified</span>
        </button>
        <button
          type="button"
          role="menuitemradio"
          aria-checked={effectiveDiffStyle === "split"}
          disabled={narrowPane}
          className="menu-item changes-toolbar__menu-item"
          onClick={() => {
            onDiffStyleChange("split");
            setOptionsOpen(false);
          }}
        >
          <span className="changes-toolbar__menu-check" aria-hidden="true">
            {effectiveDiffStyle === "split" ? <Check size={13} /> : null}
          </span>
          <span className="changes-toolbar__menu-stack">
            <span>Split</span>
            {narrowPane ? (
              <span className="changes-toolbar__menu-caption">
                Needs 620px+ pane width
              </span>
            ) : null}
          </span>
        </button>

        <div className="menu-separator" role="separator" />
        <button
          type="button"
          role="menuitemcheckbox"
          aria-checked={railOpen}
          className="menu-item changes-toolbar__menu-item"
          onClick={() => {
            onToggleRail();
            setOptionsOpen(false);
          }}
        >
          <span className="changes-toolbar__menu-check" aria-hidden="true">
            {railOpen ? <Check size={13} /> : null}
          </span>
          <span className="changes-toolbar__menu-label">Show file list</span>
        </button>
        <button
          type="button"
          role="menuitem"
          className="menu-item changes-toolbar__menu-item"
          disabled={refreshing}
          onClick={() => {
            onRefresh();
            setOptionsOpen(false);
          }}
        >
          <span className="changes-toolbar__menu-check" aria-hidden="true">
            <RefreshCw size={12} />
          </span>
          <span className="changes-toolbar__menu-label">Refresh changes</span>
        </button>

        <div className="menu-separator" role="separator" />
        <div className="changes-toolbar__menu-footer">
          <span>{SCOPE_NOTES[scope]}</span>
          {totals ? (
            <span
              className="diff-header__counts"
              aria-label="Total line changes"
            >
              <span>+{totals.additions}</span>
              <span>−{totals.deletions}</span>
            </span>
          ) : null}
        </div>
      </MenuPopover>
    </header>
  );
}
