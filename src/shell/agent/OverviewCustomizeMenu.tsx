import { useEffect, useRef, useState } from "react";
import { Check, X } from "../../ui/leanIcons";
import type { OverviewSectionPreferences } from "../../services/overviewPreferences";
import "./overview-extensions.css";

type SectionKey = keyof OverviewSectionPreferences;

const SECTION_ITEMS: readonly { key: SectionKey; label: string }[] = [
  { key: "progress", label: "Progress" },
  { key: "pullRequests", label: "Pull requests" },
  { key: "subagents", label: "Subagents" },
  { key: "backgroundTasks", label: "Background tasks" },
  { key: "goals", label: "Goals" },
  { key: "artifacts", label: "Artifacts" },
  { key: "changedFiles", label: "Changed files" },
  { key: "outputs", label: "Outputs" },
  { key: "sources", label: "Sources" },
  { key: "sessionDetails", label: "Session details" },
  { key: "uploads", label: "Uploads" },
  { key: "showActiveTasksFooter", label: "Live activity bar" },
];

export function OverviewHeader({
  chatId,
  preferences,
  docked,
  onDismiss,
}: {
  chatId: string;
  preferences: OverviewSectionPreferences | null;
  docked: boolean;
  onDismiss: () => void;
}) {
  const close = () => {
    void import("../../shared/state/overviewStore").then((m) =>
      m.useOverviewStore.getState().setChatOverviewOpen(chatId, false),
    );
    onDismiss();
  };
  return (
    <div className="agent-overview__header">
      <h4 className="agent-overview__title">Overview</h4>
      <div className="agent-overview__header-actions">
        <OverviewCustomizeMenu preferences={preferences} />
        {docked ? (
          <button
            type="button"
            className="agent-overview__icon-btn"
            aria-label="Close overview"
            title="Close overview (Ctrl+Alt+O)"
            onClick={close}
          >
            <X size={13} aria-hidden="true" />
          </button>
        ) : null}
      </div>
    </div>
  );
}

export function OverviewCustomizeMenu({
  preferences,
}: {
  preferences: OverviewSectionPreferences | null;
}) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const toggleSection = (key: SectionKey, next: boolean) => {
    void import("../../shared/state/overviewStore")
      .then(({ useOverviewStore }) =>
        useOverviewStore.getState().updatePreferences({ [key]: next }),
      )
      .catch(() => undefined);
  };

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  return (
    <div ref={rootRef} className="overview-customize-menu">
      <button
        type="button"
        className="agent-overview__icon-btn"
        aria-label="Customize overview sections"
        aria-haspopup="menu"
        aria-expanded={open}
        title="Customize sections"
        onClick={() => setOpen((prev) => !prev)}
      >
        <svg
          width="14"
          height="14"
          viewBox="0 0 16 16"
          fill="currentColor"
          aria-hidden="true"
        >
          <circle cx="8" cy="3" r="1.4" />
          <circle cx="8" cy="8" r="1.4" />
          <circle cx="8" cy="13" r="1.4" />
        </svg>
      </button>
      {open ? (
        <div
          className="overview-customize-menu__panel"
          role="menu"
          aria-label="Customize Sections"
        >
          <div className="overview-customize-menu__title">
            Customize Sections
          </div>
          {SECTION_ITEMS.map(({ key, label }) => {
            const checked = preferences?.[key] ?? key !== "uploads";
            return (
              <button
                key={key}
                type="button"
                role="menuitemcheckbox"
                aria-checked={checked}
                className="overview-customize-menu__item"
                onClick={() => toggleSection(key, !checked)}
              >
                <span
                  className="overview-customize-menu__check"
                  aria-hidden="true"
                >
                  {checked ? <Check size={13} /> : null}
                </span>
                <span>{label}</span>
              </button>
            );
          })}
        </div>
      ) : null}
    </div>
  );
}
