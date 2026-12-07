import { ChevronDown } from "../../ui/leanIcons";
import type { ReactNode } from "react";
import {
  agentRailSectionCollapsed,
  toggleAgentRailSection,
} from "./agentRailViewPrefs";

export function AgentRailSection({
  id,
  label,
  collapsible = true,
  actions,
  children,
}: {
  id: string;
  label: string;
  collapsible?: boolean;
  actions?: ReactNode;
  children: ReactNode;
}) {
  const collapsed = collapsible && agentRailSectionCollapsed(id);
  return (
    <section className="agent-rail-section" aria-label={label}>
      <div className="agent-rail-section__header">
        {collapsible ? (
          <button
            className="agent-rail-section__disclosure"
            type="button"
            aria-expanded={!collapsed}
            onClick={() => toggleAgentRailSection(id)}
          >
            <span>{label}</span>
            <ChevronDown
              className="agent-rail-section__chevron"
              size={12}
              aria-hidden="true"
            />
          </button>
        ) : (
          <h2 className="agent-rail-section__label" tabIndex={-1}>
            {label}
          </h2>
        )}
        {actions ? (
          <div className="agent-rail-section__actions">{actions}</div>
        ) : null}
      </div>
      {collapsed ? null : children}
    </section>
  );
}
