import { create } from "zustand";

/** What the Agent sidebar panel beside the icon rail lists. Disposable
 *  rendering state: a reload starts on Home. */
export type AgentPanelView = "home" | "recent" | "projects" | "harnesses";

export const useAgentPanelView = create<{ view: AgentPanelView }>(() => ({
  view: "home",
}));
