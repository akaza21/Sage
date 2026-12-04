import { useEffect, useRef, useState } from "react";
import { useEditorSettingsStore } from "../app/editorSettingsStore";
import { useSettingsPageRequest } from "../app/settingsPageRequest";
import type { SettingsPageId } from "../domain/settingsNavigation";
import { LazyModuleBoundary } from "../ui/LazyModuleBoundary";

const loadUnifiedSettingsBody = () =>
  import("../features/settings/AgentSettingsSurface").then((m) => ({
    default: m.UnifiedSettingsBody,
  }));

/** Unified settings hosted inside the Editor's Settings tab. */
export function SettingsSurface() {
  const [query, setQuery] = useState("");
  const searchInputRef = useRef<HTMLInputElement>(null);
  const [activePageId, setActivePageId] = useState<SettingsPageId>(
    () => useSettingsPageRequest.getState().page ?? "editor",
  );
  const editorLoading = useEditorSettingsStore(
    (s) => s.persistencePhase === "loading",
  );

  useEffect(() => {
    const consume = (s: {
      page: SettingsPageId | null;
      focusSearch: boolean;
    }) => {
      if (s.page) {
        setActivePageId(s.page);
        setQuery("");
      }
      if (s.focusSearch && !document.activeElement?.closest(".tab-strip"))
        searchInputRef.current?.focus();
      if (s.page || s.focusSearch)
        useSettingsPageRequest.setState({ page: null, focusSearch: false });
    };
    consume(useSettingsPageRequest.getState());
    return useSettingsPageRequest.subscribe(consume);
  }, []);

  return (
    <section
      className="settings-surface settings-surface--unified"
      aria-label="Settings"
      aria-busy={activePageId === "editor" && editorLoading}
    >
      <h1 className="sr-only">Settings</h1>
      <LazyModuleBoundary
        label="Settings"
        load={loadUnifiedSettingsBody}
        render={(Body) => (
          <Body
            variant="tab"
            activePageId={activePageId}
            onSelectPage={setActivePageId}
            query={query}
            onQueryChange={setQuery}
            searchInputRef={searchInputRef}
          />
        )}
      />
    </section>
  );
}
