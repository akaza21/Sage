import type { ReactNode } from "react";
import { useUiAppearanceStore } from "../../app/uiAppearanceStore";
import {
  UI_DENSITIES,
  UI_FONT_SIZES,
  UI_THEMES,
} from "../../domain/uiAppearance";
import { uiDensityCopy, uiThemeCopy } from "../../domain/uiAppearanceCopy";
import { Notice } from "../../ui/Notice";
import { SettingsRow } from "./SettingsRow";

/** Shared select-control SettingsRow for Appearance and Chat settings pages. */
export function SettingsSelectRow({
  title,
  description,
  value,
  disabled,
  placeholder,
  onChange,
  children,
}: {
  title: string;
  description?: string;
  value: string | number;
  disabled?: boolean;
  placeholder?: string;
  onChange: (value: string) => void;
  children: ReactNode;
}) {
  return (
    <SettingsRow title={title} description={description}>
      <select
        className="select"
        aria-label={title}
        disabled={disabled}
        value={value}
        onChange={(event) => onChange(event.target.value)}
      >
        {placeholder ? (
          <option value="" disabled>
            {placeholder}
          </option>
        ) : null}
        {children}
      </select>
    </SettingsRow>
  );
}

export function AgentAppearanceSettings() {
  const appearance = useUiAppearanceStore((state) => state.appearance);
  const ready = useUiAppearanceStore((state) => state.ready);
  const error = useUiAppearanceStore((state) => state.error);
  const setAppearance = useUiAppearanceStore((state) => state.setAppearance);
  const restore = useUiAppearanceStore((state) => state.restore);
  return (
    <>
      <div className="agent-settings__card">
        <SettingsRow
          title="Theme"
          description={uiThemeCopy(appearance.theme).description}
        >
          <div
            className="settings-segmented"
            role="radiogroup"
            aria-label="Theme"
          >
            {UI_THEMES.map((theme) => {
              const selected = appearance.theme === theme;
              return (
                <button
                  key={theme}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  disabled={!ready}
                  className={`settings-segmented__option${selected ? " settings-segmented__option--active" : ""}`}
                  onClick={() => setAppearance({ ...appearance, theme })}
                >
                  {uiThemeCopy(theme).label}
                </button>
              );
            })}
          </div>
        </SettingsRow>
        <SettingsSelectRow
          title="Interface font size"
          description="Adjust interface and chat text, not the code editor."
          disabled={!ready}
          value={appearance.fontSize}
          onChange={(value) => {
            const fontSize = UI_FONT_SIZES.find(
              (size) => size === Number(value),
            );
            if (fontSize) setAppearance({ ...appearance, fontSize });
          }}
        >
          {UI_FONT_SIZES.map((size) => (
            <option key={size} value={size}>
              {size}px
            </option>
          ))}
        </SettingsSelectRow>
        <SettingsSelectRow
          title="Interface density"
          description={uiDensityCopy(appearance.density).description}
          disabled={!ready}
          value={appearance.density}
          onChange={(value) => {
            const density = UI_DENSITIES.find((item) => item === value);
            if (density) setAppearance({ ...appearance, density });
          }}
        >
          {UI_DENSITIES.map((density) => (
            <option key={density} value={density}>
              {uiDensityCopy(density).label}
            </option>
          ))}
        </SettingsSelectRow>
      </div>
      {error ? (
        <Notice
          identity="settings:appearance"
          severity="warning"
          message={error}
          action={{ label: "Reload appearance", onClick: () => void restore() }}
        />
      ) : !ready ? (
        <p role="status">Loading appearance settings...</p>
      ) : null}
    </>
  );
}
