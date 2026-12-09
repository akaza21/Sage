import { Activity, useEffect, useRef, useState } from "react";
import {
  admitSettingsPageId,
  type SettingsPageId,
} from "../../domain/settingsNavigation";
import { ModalDialog } from "../../ui/ModalDialog";
import { X } from "../../ui/leanIcons";
import { useDocumentVisible } from "../../ui/useRetainedElement";
import "./agent-settings.css";
import { UnifiedSettingsBody } from "./UnifiedSettingsBody";
import {
  returnFocusToAgentSettingsOpener,
  useAgentSettingsState,
  type AgentSettingsPage,
} from "../../shared/state/agentSettingsState";
import {
  dismissNestedSettingsLayer,
  keepsSettingsEscape,
} from "./settingsEscapeLayer";

export { UnifiedSettingsBody };

export default AgentSettingsSurface;

export function AgentSettingsSurface({
  chatRuntimeOwned = false,
}: {
  chatRuntimeOwned?: boolean;
  onOpenEditorSettings?: () => void;
}) {
  const documentVisible = useDocumentVisible();
  const { page: requestedAgentPage, open, close } = useAgentSettingsState();
  const surfaceRef = useRef<HTMLDivElement | null>(null);
  const initialFocusRef = useRef<HTMLButtonElement | null>(null);
  const [activePageId, setActivePageId] = useState<SettingsPageId>(() =>
    admitSettingsPageId(requestedAgentPage ?? "appearance"),
  );
  const [lastRequested, setLastRequested] = useState(requestedAgentPage);
  if (requestedAgentPage !== lastRequested) {
    setLastRequested(requestedAgentPage);
    if (requestedAgentPage)
      setActivePageId(admitSettingsPageId(requestedAgentPage));
  }
  const [query, setQuery] = useState("");
  useEffect(() => {
    const surface = surfaceRef.current;
    return () => returnFocusToAgentSettingsOpener(surface);
  }, []);
  const handleSelectPage = (pageId: SettingsPageId) => {
    setActivePageId(pageId);
    if (pageId !== "editor" && pageId !== "keyboard") {
      open((pageId[0].toUpperCase() + pageId.slice(1)) as AgentSettingsPage);
    }
  };

  return (
    <ModalDialog
      className="agent-settings"
      labelledBy="agent-settings-label"
      initialFocusRef={initialFocusRef}
      onPointerDown={(event) => {
        if (event.target === event.currentTarget) close();
      }}
      onDismiss={() => {
        if (keepsSettingsEscape(document.activeElement)) return;
        if (dismissNestedSettingsLayer()) return;
        close();
      }}
    >
      <span id="agent-settings-label" hidden>
        Settings
      </span>
      <div
        ref={surfaceRef}
        className="agent-settings__frame agent-settings__frame--unified"
        onKeyDown={(event) => {
          if (
            event.key === "Escape" &&
            keepsSettingsEscape(event.target as Element)
          ) {
            event.stopPropagation();
          }
        }}
      >
        <Activity mode={documentVisible ? "visible" : "hidden"}>
          <UnifiedSettingsBody
            variant="modal"
            activePageId={activePageId}
            onSelectPage={handleSelectPage}
            query={query}
            onQueryChange={setQuery}
            initialFocusRef={initialFocusRef}
            chatRuntimeOwned={chatRuntimeOwned}
          />
        </Activity>
        <button
          type="button"
          className="pill-button agent-settings__close"
          aria-label="Close settings"
          data-tooltip="Close"
          onClick={close}
        >
          <X size={16} aria-hidden="true" />
        </button>
      </div>
    </ModalDialog>
  );
}
