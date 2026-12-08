import { useEditorSettingsStore } from "../../shared/state/editorSettingsStore";
import {
  EDITOR_SETTINGS,
  type BooleanSettingSpec,
  type ChoiceSettingSpec,
  type EditorSettingKey,
  type EditorSettings,
  type IntegerSettingSpec,
  sameEditorSettingValue,
} from "../../domain/editorSettingsCatalogue";
import { EDITOR_SETTING_COPY } from "../../domain/editorSettingsCopy";
import {
  EDITOR_SETTING_CHOICE_LABELS,
  EDITOR_SETTING_GROUPS,
  EDITOR_SETTING_UNITS,
} from "./editorSettingControlCopy";
import { usesMetaModifier } from "../../ui/shortcutLabel";
import { GlobListSetting } from "./GlobListSetting";

function controlId(key: EditorSettingKey) {
  return key
    .replace(".", "-")
    .replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`);
}

function withUnit(value: number, unit: string) {
  return unit === "px" ? `${value}px` : `${value} ${unit}`;
}

function SettingCopy({
  id,
  label,
  description,
  defaultLabel,
}: {
  id: string;
  label: string;
  description: string;
  defaultLabel: string;
}) {
  return (
    <div className="settings-surface__copy">
      <label htmlFor={id}>{label}</label>
      <p id={`${id}-description`}>{description}</p>
      <small id={`${id}-default`}>Default: {defaultLabel}</small>
    </div>
  );
}

function ToggleSetting({
  spec,
  checked,
  disabled,
  onChange,
}: {
  spec: BooleanSettingSpec;
  checked: boolean;
  disabled: boolean;
  onChange: (checked: boolean) => void;
}) {
  const id = controlId(spec.key as EditorSettingKey);
  const copy = EDITOR_SETTING_COPY[spec.key as EditorSettingKey];
  return (
    <div className="settings-surface__row">
      <SettingCopy
        id={id}
        label={copy.label}
        description={copy.description}
        defaultLabel={spec.default ? "On" : "Off"}
      />
      <div className="settings-surface__toggle">
        <input
          id={id}
          className="switch"
          type="checkbox"
          role="switch"
          checked={checked}
          disabled={disabled}
          aria-describedby={`${id}-description ${id}-default`}
          onChange={(event) => onChange(event.target.checked)}
        />
      </div>
    </div>
  );
}

function SelectSetting({
  spec,
  value,
  disabled,
  onChange,
}: {
  spec: IntegerSettingSpec | ChoiceSettingSpec;
  value: number | string;
  disabled: boolean;
  onChange: (value: string) => void;
}) {
  const id = controlId(spec.key as EditorSettingKey);
  const copy = EDITOR_SETTING_COPY[spec.key as EditorSettingKey];
  const label = (choice: number | string) => {
    if (spec.kind !== "choice")
      return withUnit(
        Number(choice),
        EDITOR_SETTING_UNITS[spec.key as EditorSettingKey] ?? "",
      );
    const entry =
      EDITOR_SETTING_CHOICE_LABELS[spec.key as EditorSettingKey]?.[choice];
    return Array.isArray(entry)
      ? entry[usesMetaModifier() ? 1 : 0]
      : (entry ?? String(choice));
  };
  return (
    <div className="settings-surface__row">
      <SettingCopy
        id={id}
        label={copy.label}
        description={copy.description}
        defaultLabel={label(spec.default)}
      />
      <select
        className="select"
        id={id}
        value={value}
        disabled={disabled}
        aria-describedby={`${id}-description ${id}-default`}
        onChange={(event) => onChange(event.target.value)}
      >
        {spec.choices.map((choice: number | string) => (
          <option key={choice} value={choice}>
            {label(choice)}
          </option>
        ))}
      </select>
    </div>
  );
}

export function SettingsEditorPage({
  visible,
  controlsDisabled,
}: {
  visible: Set<string>;
  controlsDisabled: boolean;
}) {
  const settings = useEditorSettingsStore((state) => state.settings);
  const setSettings = useEditorSettingsStore((state) => state.setSettings);
  const reset = useEditorSettingsStore((state) => state.reset);
  const atDefaults = EDITOR_SETTINGS.every((spec) =>
    sameEditorSettingValue(settings[spec.key], spec.default),
  );
  return (
    <section
      className="settings-surface__section"
      aria-labelledby="editor-appearance-heading"
    >
      <header className="settings-surface__section-header">
        <h2 id="editor-appearance-heading">Editor Appearance</h2>
        <p>These choices apply to the editor, Explorer and Search.</p>
      </header>
      {EDITOR_SETTING_GROUPS.map((group) => {
        const specs = EDITOR_SETTINGS.filter(
          (spec) =>
            EDITOR_SETTING_COPY[spec.key].group === group &&
            visible.has(spec.key),
        );
        if (specs.length === 0) return null;
        const headingId = `editor-${group.toLowerCase()}-heading`;
        return (
          <section
            key={group}
            className="settings-surface__group"
            role="group"
            aria-labelledby={headingId}
          >
            <h3 id={headingId}>{group}</h3>
            {specs.map((spec) =>
              spec.kind === "boolean" ? (
                <ToggleSetting
                  key={spec.key}
                  spec={spec}
                  checked={settings[spec.key]}
                  disabled={controlsDisabled}
                  onChange={(checked) => setSettings({ [spec.key]: checked })}
                />
              ) : spec.kind === "globs" ? (
                <GlobListSetting
                  key={spec.key}
                  spec={spec}
                  id={controlId(spec.key)}
                  patterns={settings[spec.key]}
                  disabled={controlsDisabled}
                  onChange={(patterns) => setSettings({ [spec.key]: patterns })}
                />
              ) : (
                <SelectSetting
                  key={spec.key}
                  spec={spec}
                  value={settings[spec.key]}
                  disabled={controlsDisabled}
                  onChange={(value) =>
                    setSettings({
                      [spec.key]:
                        spec.kind === "choice" ? value : Number(value),
                    } as Partial<EditorSettings>)
                  }
                />
              ),
            )}
          </section>
        );
      })}
      {visible.has("reset") ? (
        <footer className="settings-surface__footer">
          <button
            className="button button--compact"
            type="button"
            disabled={controlsDisabled || atDefaults}
            onClick={reset}
          >
            Reset Editor Appearance
          </button>
        </footer>
      ) : null}
    </section>
  );
}
