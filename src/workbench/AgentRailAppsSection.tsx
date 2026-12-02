import { useState } from "react";
import { ChevronDown, Plus } from "../ui/leanIcons";
import {
  agentRailSectionCollapsed,
  expandAgentRailSection,
  toggleAgentRailSection,
  useAgentRailViewPrefs,
} from "./agentRailViewPrefs";
import { PinnedAppsSection } from "./PinnedAppsSection";

export function AgentRailAppsSection({
  currentProjectId,
}: {
  currentProjectId: string | null;
}) {
  useAgentRailViewPrefs();
  const [addOpen, setAddOpen] = useState(false);
  const collapsed = agentRailSectionCollapsed("apps");
  return (
    <section className="agent-rail-section" aria-label="Apps">
      <div className="agent-rail-section__header">
        <button
          className="agent-rail-section__disclosure"
          type="button"
          aria-expanded={!collapsed}
          onClick={() => toggleAgentRailSection("apps")}
        >
          <span>Apps</span>
          <ChevronDown
            className="agent-rail-section__chevron"
            size={12}
            aria-hidden="true"
          />
        </button>
        <div className="agent-rail-section__actions">
          <button
            type="button"
            aria-label="Pin web app"
            data-tooltip=""
            onClick={() => {
              if (collapsed) {
                expandAgentRailSection("apps");
                setAddOpen(true);
              } else {
                setAddOpen((open) => !open);
              }
            }}
          >
            <Plus size={14} aria-hidden="true" />
          </button>
        </div>
      </div>
      {collapsed ? null : (
        <PinnedAppsSection
          currentProjectId={currentProjectId}
          addOpen={addOpen}
          onAddOpenChange={setAddOpen}
        />
      )}
    </section>
  );
}
