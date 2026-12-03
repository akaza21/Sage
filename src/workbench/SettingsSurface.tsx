import { Notice } from "../ui/Notice";
import { useEffect, useState } from "react";

import { useEditorSettingsStore } from "../app/editorSettingsStore";
import { useSettingsPageRequest } from "../app/settingsPageRequest";
import {
  SETTINGS_KEYMAP_SCOPES,
  SETTINGS_PAGES,
  matchingSettingsEntryIds,
  pagesWithMatches,
  type SettingsPageId,
} from "../domain/settingsNavigation";
import { SettingsBrowserShortcuts } from "./settings/SettingsBrowserShortcuts";
import { SettingsEditorPage } from "./settings/SettingsEditorPage";
import { SettingsKeyboardPage } from "./settings/SettingsKeyboardPage";
import { SettingsNav } from "./settings/SettingsNav";

/** Editor settings: the Settings tab of the Editor's File / Diff strip. */
export function SettingsSurface() {
  const [query, setQuery] = useState("");
  const [activePageId, setActivePageId] = useState<SettingsPageId>(
    () => useSettingsPageRequest.getState().page ?? SETTINGS_PAGES[0].id,
  );
  useEffect(() => {
    const clear = () => useSettingsPageRequest.setState({ page: null });
    clear();
    return useSettingsPageRequest.subscribe(({ page }) => {
      if (!page) return;
      setActivePageId(page);
      setQuery("");
      clear();
    });
  }, []);
  const {
    persistenceMessage,
    persistenceClosing,
    persistenceReady,
    persistencePhase,
    retryPersistence,
  } = useEditorSettingsStore();
  const visible = matchingSettingsEntryIds(query, activePageId);
  const matchingPageIds = pagesWithMatches(query);
  const handleQueryChange = (next: string) => {
    setQuery(next);
    const matches = pagesWithMatches(next);
    if (!matches.has(activePageId)) {
      const [first] = matches;
      if (first) setActivePageId(first);
    }
  };
  const activePage = SETTINGS_PAGES.find((page) => page.id === activePageId);
  const controlsDisabled = !persistenceReady || persistenceClosing;

  return (
    <section
      className="settings-surface"
      aria-label="Settings"
      aria-busy={persistencePhase === "loading"}
    >
      <header className="settings-surface__header">
        <h1 className="sr-only">Settings</h1>
        <label className="settings-surface__search">
          <span className="sr-only">Search settings</span>
          <input
            autoFocus
            className="input"
            type="search"
            value={query}
            onChange={(event) => handleQueryChange(event.target.value)}
            placeholder="Search settings"
          />
        </label>
      </header>
      <SettingsNav
        activePageId={activePageId}
        matchingPageIds={matchingPageIds}
        onSelect={setActivePageId}
      />
      <div className="settings-surface__content">
        <p className="settings-surface__scope">
          Editor settings. Agent settings open from Agent mode.
        </p>
        <p className="settings-surface__description">
          {activePage?.description}
        </p>
        {persistenceMessage ? (
          <div className="settings-surface__notice">
            <Notice
              identity="settings:editor-persistence"
              severity="warning"
              message={persistenceMessage}
              action={
                persistenceClosing
                  ? undefined
                  : { label: "Retry", onClick: retryPersistence }
              }
            />
          </div>
        ) : persistencePhase === "loading" ? (
          <div className="settings-surface__notice">
            <Notice
              identity="settings:editor-persistence:loading"
              severity="info"
              message="Loading editor settings…"
              progress
            />
          </div>
        ) : null}
        {visible.size === 0 ? (
          <p className="settings-surface__empty" role="status">
            No matching settings.
          </p>
        ) : activePageId === "keyboard" ? (
          <SettingsKeyboardPage
            scopes={SETTINGS_KEYMAP_SCOPES}
            visible={visible}
          >
            {query.trim() ? null : <SettingsBrowserShortcuts />}
          </SettingsKeyboardPage>
        ) : (
          <SettingsEditorPage
            visible={visible}
            controlsDisabled={controlsDisabled}
          />
        )}
      </div>
    </section>
  );
}
