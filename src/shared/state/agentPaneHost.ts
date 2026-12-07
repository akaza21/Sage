/**
 * The app stores pane views read. Each store binds itself as it is created,
 * so shared state never imports src/app; an unbound store reads as its
 * untouched initial state.
 */
export const agentPaneStores: {
  workbench?: { getState(): { activeTabId: string | null } };
  subagent?: { getState(): { select(selected: boolean): void } };
} = {};
