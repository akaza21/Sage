import type { ReactNode } from "react";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import { SettingsRow } from "./SettingsRow";

const loadAppearancePage = () => import("./AppearanceThemeCustomizer");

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
          <option value="" disabled hidden>
            {placeholder}
          </option>
        ) : null}
        {children}
      </select>
    </SettingsRow>
  );
}

export function AgentAppearanceSettings() {
  return (
    <LazyModuleBoundary
      label="Appearance settings"
      load={loadAppearancePage}
      render={(AppearancePage) => <AppearancePage />}
    />
  );
}
