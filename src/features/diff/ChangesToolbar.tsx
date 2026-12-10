import { useId, useRef, useState, type ReactNode } from "react";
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

function MenuChoice({
  role = "menuitemradio",
  checked,
  icon,
  label,
  count,
  disabled,
  title,
  onClick,
}: {
  role?: "menuitem" | "menuitemradio" | "menuitemcheckbox";
  checked?: boolean;
  icon?: ReactNode;
  label: ReactNode;
  count?: number;
  disabled?: boolean;
  title?: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      role={role}
      aria-checked={role === "menuitem" ? undefined : checked}
      className="menu-item changes-toolbar__menu-item"
      disabled={disabled}
      title={title}
      onClick={onClick}
    >
      <span className="changes-toolbar__menu-check" aria-hidden="true">
        {icon ?? (checked ? <Check size={13} /> : null)}
      </span>
      {typeof label === "string" ? (
        <span className="changes-toolbar__menu-label">{label}</span>
      ) : (
        label
      )}
      {count !== undefined ? (
        <span className="changes-toolbar__count">{count}</span>
      ) : null}
    </button>
  );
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
  const [scopeOpen, setScopeOpen] = useState(false);
  const [optionsOpen, setOptionsOpen] = useState(false);
  const scopeId = useId();
  const optionsId = useId();
  const scopeTrigger = useRef<HTMLButtonElement>(null);
  const optionsTrigger = useRef<HTMLButtonElement>(null);

  const scopeCount = counts[scope];

  const chooseScope = (next: ChangesScope) => {
    setScopeOpen(false);
    onScopeChange(next);
  };
  const pickOption = (run: () => void) => () => {
    run();
    setOptionsOpen(false);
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
        {(["thisTurn", "thisChat"] as const).map((id) => (
          <MenuChoice
            key={id}
            checked={scope === id}
            label={SCOPE_LABELS[id]}
            count={counts[id]}
            onClick={() => chooseScope(id)}
          />
        ))}
        <div className="menu-separator" role="separator" />
        {(["unstaged", "staged"] as const).map((id) => (
          <MenuChoice
            key={id}
            checked={scope === id}
            label={SCOPE_LABELS[id]}
            count={counts[id]}
            disabled={!gitAvailable}
            title={!gitAvailable ? "Git unavailable" : undefined}
            onClick={() => chooseScope(id)}
          />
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
          <MenuChoice
            key={mode}
            checked={viewMode === mode}
            label={label}
            onClick={pickOption(() => onViewModeChange(mode))}
          />
        ))}

        <div className="menu-separator" role="separator" />
        <div className="menu-group-label">Diff style</div>
        <MenuChoice
          checked={effectiveDiffStyle === "unified"}
          label="Unified"
          onClick={pickOption(() => onDiffStyleChange("unified"))}
        />
        <MenuChoice
          checked={effectiveDiffStyle === "split"}
          disabled={narrowPane}
          label={
            <span className="changes-toolbar__menu-stack">
              <span>Split</span>
              {narrowPane ? (
                <span className="changes-toolbar__menu-caption">
                  Needs 620px+ pane width
                </span>
              ) : null}
            </span>
          }
          onClick={pickOption(() => onDiffStyleChange("split"))}
        />

        <div className="menu-separator" role="separator" />
        <MenuChoice
          role="menuitemcheckbox"
          checked={railOpen}
          label="Show file list"
          onClick={pickOption(onToggleRail)}
        />
        <MenuChoice
          role="menuitem"
          icon={<RefreshCw size={12} />}
          label="Refresh changes"
          disabled={refreshing}
          onClick={pickOption(onRefresh)}
        />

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
