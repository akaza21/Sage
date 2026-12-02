import { useEffect, useState } from "react";
import { useWorkbenchStore } from "../../app/store";
import { errorMessage } from "../../domain/errors";
import { invokeNative, isTauriRuntime } from "../../ports/nativeInvoke";
import { Notice } from "../../ui/Notice";
import { SettingsRow } from "./SettingsRow";

export interface TitlePreferences {
  enabled: boolean;
  modelOverrides: Record<string, string>;
}

const DEFAULT_PREFERENCES: TitlePreferences = {
  enabled: true,
  modelOverrides: {},
};

function decodeTitlePreferences(raw: unknown): TitlePreferences {
  if (!raw || typeof raw !== "object") return DEFAULT_PREFERENCES;
  const candidate = raw as {
    enabled?: unknown;
    modelOverrides?: unknown;
  };
  const modelOverrides: Record<string, string> = {};
  if (
    candidate.modelOverrides &&
    typeof candidate.modelOverrides === "object"
  ) {
    for (const [key, value] of Object.entries(
      candidate.modelOverrides as Record<string, unknown>,
    )) {
      if (typeof value === "string" && value.trim())
        modelOverrides[key] = value.trim();
    }
  }
  return {
    enabled: typeof candidate.enabled === "boolean" ? candidate.enabled : true,
    modelOverrides,
  };
}

export default function AgentTitleSettings() {
  const native = isTauriRuntime();
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const selectedHarnessId = useWorkbenchStore(
    (state) => state.selectedHarnessId,
  );
  const models = useWorkbenchStore((state) => state.models);
  const harness = harnesses.find((item) => item.id === selectedHarnessId);
  const [prefs, setPrefs] = useState<TitlePreferences | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!native) return;
    let active = true;
    void invokeNative<unknown>("get_title_preferences")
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
    void invokeNative<unknown>("set_title_preferences", { preferences: next })
      .then((raw) => setPrefs(decodeTitlePreferences(raw)))
      .catch((cause) => setError(errorMessage(cause)))
      .finally(() => setSaving(false));
  };

  const enabled = prefs?.enabled ?? true;
  const currentOverride =
    (harness ? prefs?.modelOverrides[harness.id] : undefined) ?? "";

  const modelOptions: Array<{ id: string; label: string }> = [];
  if (
    harness?.id === "claude-code" &&
    !models.some((model) => model.id === "haiku")
  ) {
    modelOptions.push({ id: "haiku", label: "Claude Haiku (fast)" });
  }
  for (const model of models.slice(0, 200)) {
    modelOptions.push({ id: model.id, label: model.name });
  }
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
