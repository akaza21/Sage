import { useState, type ReactNode } from "react";

/**
 * Clamps a long prompt to six lines. The fade and Expand show only while the
 * text overflows (a scroll-state container query), so nothing is measured.
 */
export function UserPromptClamp({ children }: { children: ReactNode }) {
  const [expanded, setExpanded] = useState(false);
  return (
    <div className="acp-message__clamp" data-expanded={expanded || undefined}>
      {children}
      {expanded ? null : (
        <button
          type="button"
          className="acp-message__expand"
          onClick={() => setExpanded(true)}
        >
          Expand
        </button>
      )}
    </div>
  );
}
