import {
  useHarnessModels,
  useHarnesses,
  useSelectedHarnessId,
} from "../../app/workbenchReads";
import { useEffect, useState } from "react";
import { errorMessage } from "../../domain/errors";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import {
  buildTitleModelOptions,
  decodeTitlePreferences,
  DEFAULT_TITLE_PREFERENCES as DEFAULT_PREFERENCES,
  getTitlePreferences,
  setTitlePreferences,
  type TitlePreferences,
} from "./api/titleSettingsApi";
import { Notice } from "../../ui/Notice";
import { SettingsRow } from "./SettingsRow";

export type { TitlePreferences };

export default function AgentTitleSettings() {
  const native = isTauriRuntime();
  const harnesses = useHarnesses();
  const selectedHarnessId = useSelectedHarnessId();
  const models = useHarnessModels();
  const harness = harnesses.find((item) => item.id === selectedHarnessId);
  const [prefs, setPrefs] = useState<TitlePreferences | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!native) return;
    let active = true;
    void getTitlePreferences()
      .then((raw) => {
        if (active) setPrefs(decodeTitlePreferences(raw));
      })
      .catch((cause) => {
        if (active) setError(errorMessage(cause));
      });
    return () => {
      active = false;
    };
  }, [native]);

  if (!native) {
    return (
      <p role="status">
        Thread title settings are available in the desktop app.
      </p>
    );
  }

  const persist = (next: TitlePreferences) => {
    setSaving(true);
    setError(null);
    void setTitlePreferences(next)
      .then((raw) => setPrefs(decodeTitlePreferences(raw)))
      .catch((cause) => setError(errorMessage(cause)))
      .finally(() => setSaving(false));
  };

  const enabled = prefs?.enabled ?? true;
  const currentOverride =
    (harness ? prefs?.modelOverrides[harness.id] : undefined) ?? "";

  const modelOptions = buildTitleModelOptions(harness?.id, models);
  if (
    currentOverride &&
    !modelOptions.some((option) => option.id === currentOverride)
  ) {
    modelOptions.unshift({ id: currentOverride, label: currentOverride });
  }

  const notice = error ? (
    <Notice
      identity="settings:thread-titles"
      severity="warning"
      message={error}
    />
  ) : null;

  return (
    <div className="agent-settings__card">
      <SettingsRow
        title="Auto-generate thread titles"
        description="Summarize the first prompt into a concise 3–6 word title as soon as a new chat starts."
        notice={notice}
      >
        <input
          className="switch"
          type="checkbox"
          role="switch"
          aria-label="Auto-generate thread titles"
          checked={enabled}
          disabled={prefs === null || saving}
          onChange={(event) => {
            if (!prefs) return;
            persist({ ...prefs, enabled: event.target.checked });
          }}
        />
      </SettingsRow>
      <SettingsRow
        title={
          harness
            ? `Title generation model (${harness.name})`
            : "Title generation model"
        }
        description="Saved per harness. Auto uses Claude Haiku on Claude Code, gpt-5.6-luna (low effort) on Codex, or your active model with thinking off on Pi."
      >
        <select
          className="select"
          aria-label="Title generation model"
          value={currentOverride}
          disabled={prefs === null || !enabled || !harness || saving}
          onChange={(event) => {
            if (!prefs || !harness) return;
            const nextOverrides = { ...prefs.modelOverrides };
            if (event.target.value)
              nextOverrides[harness.id] = event.target.value;
            else delete nextOverrides[harness.id];
            persist({ ...prefs, modelOverrides: nextOverrides });
          }}
        >
          <option value="">Auto (fast model)</option>
          {modelOptions.map((option) => (
            <option key={option.id} value={option.id}>
              {option.label}
            </option>
          ))}
        </select>
      </SettingsRow>
    </div>
  );
}
