import { useEffect, useState } from "react";
import { errorMessage } from "../../domain/errors";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import { Notice } from "../../ui/Notice";
import { setArtifactOpenPreference } from "../artifacts/artifactStoreActions";
import { artifactsDesktop } from "../artifacts/artifactsDesktop";
import { SettingsRow } from "./SettingsRow";

export default function AgentArtifactSettings() {
  const native = isTauriRuntime();
  const [autoOpen, setAutoOpen] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!native) return;
    let current = true;
    void artifactsDesktop
      .getArtifactPreferences()
      .then((prefs) => {
        if (!current) return;
        setAutoOpen(prefs.autoOpenArtifacts);
        setArtifactOpenPreference(prefs.autoOpenArtifacts, true);
      })
      .catch((cause) => {
        if (current) setError(errorMessage(cause));
      });
    return () => {
      current = false;
    };
  }, [native]);

  if (!native) {
    return (
      <p role="status">Artifact settings are available in the desktop app.</p>
    );
  }

  const toggle = (nextValue: boolean) => {
    setSaving(true);
    setError(null);
    void artifactsDesktop
      .setArtifactPreferences({ autoOpenArtifacts: nextValue })
      .then((updated) => {
        setAutoOpen(updated.autoOpenArtifacts);
        setArtifactOpenPreference(updated.autoOpenArtifacts, true);
      })
      .catch((cause) => setError(errorMessage(cause)))
      .finally(() => setSaving(false));
  };

  return (
    <div className="agent-settings__card">
      <SettingsRow
        title="Auto-open artifacts in right pane"
        description="Automatically open the right pane when the agent creates or updates an artifact."
        notice={
          error ? (
            <Notice
              identity="settings:artifact-auto-open"
              severity="warning"
              message={error}
            />
          ) : null
        }
      >
        <input
          className="switch"
          type="checkbox"
          role="switch"
          aria-label="Auto-open artifacts in right pane"
          checked={autoOpen ?? true}
          disabled={autoOpen === null || saving}
          onChange={(event) => toggle(event.target.checked)}
        />
      </SettingsRow>
    </div>
  );
}
