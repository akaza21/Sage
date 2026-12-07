/** App stores bound on creation so shared state never imports src/app. */
export const agentPaneStores: {
  workbench?: { getState(): { activeTabId: string | null } };
  subagent?: { getState(): { select(selected: boolean): void } };
} = {};
