import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  DEFAULT_DARK_THEME,
  DEFAULT_LIGHT_THEME,
  normalizeHex,
  type ThemeColors,
  type UiTheme,
} from "../../domain/uiAppearance";
import { lucideIcon } from "../../ui/leanIconCore";
import { ChevronRight, Laptop } from "../../ui/leanIcons";
import { SettingsRow } from "./SettingsRow";

const SunIcon = lucideIcon("sun", [
  ["circle", { cx: "12", cy: "12", r: "4" }],
  "M12 2v2",
  "M12 20v2",
  "m4.93 4.93 1.41 1.41",
  "m17.66 17.66 1.41 1.41",
  "M2 12h2",
  "M20 12h2",
  "m6.34 17.66-1.41 1.41",
  "m19.07 4.93-1.41 1.41",
]);
const MoonIcon = lucideIcon("moon", ["M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"]);
export const THEME_ICONS: Record<UiTheme, typeof Laptop> = {
  system: Laptop,
  light: SunIcon,
  dark: MoonIcon,
};

export function SegmentedRow<T extends string>({
  title,
  description,
  options,
  value,
  disabled,
  label,
  onChange,
}: {
  title: string;
  description?: string;
  options: readonly T[];
  value: T;
  disabled: boolean;
  label: (option: T) => ReactNode;
  onChange: (option: T) => void;
}) {
  return (
    <SettingsRow title={title} description={description}>
      <div className="settings-segmented" role="radiogroup" aria-label={title}>
        {options.map((option) => {
          const selected = value === option;
          return (
            <button
              key={option}
              type="button"
              role="radio"
              aria-checked={selected}
              disabled={disabled}
              className={`settings-segmented__option${selected ? " settings-segmented__option--active" : ""}`}
              onClick={() => onChange(option)}
            >
              {label(option)}
            </button>
          );
        })}
      </div>
    </SettingsRow>
  );
}

export interface ThemePreset extends ThemeColors {
  label: string;
}

export const DARK_PRESETS: readonly ThemePreset[] = [
  { ...DEFAULT_DARK_THEME, label: "Onyx (Default)" },
  {
    preset: "everforest-dark",
    label: "Everforest Dark",
    background: "#272E33",
    foreground: "#D3C6AA",
    accent: "#A7C080",
  },
  {
    preset: "nord",
    label: "Nord",
    background: "#2E3440",
    foreground: "#ECEFF4",
    accent: "#88C0D0",
  },
  {
    preset: "midnight",
    label: "Midnight",
    background: "#0B1020",
    foreground: "#E6EDF7",
    accent: "#60A5FA",
  },
  {
    preset: "solarized-dark",
    label: "Solarized Dark",
    background: "#002B36",
    foreground: "#EEE8D5",
    accent: "#268BD2",
  },
];

export const LIGHT_PRESETS: readonly ThemePreset[] = [
  { ...DEFAULT_LIGHT_THEME, label: "Default Light" },
  {
    preset: "everforest-light",
    label: "Everforest Light",
    background: "#FDF6E3",
    foreground: "#5C6A72",
    accent: "#8DA101",
  },
  {
    preset: "paper",
    label: "Paper",
    background: "#F7F4EE",
    foreground: "#1F1D1A",
    accent: "#1D4ED8",
  },
  {
    preset: "solarized-light",
    label: "Solarized Light",
    background: "#FDF6E3",
    foreground: "#073642",
    accent: "#268BD2",
  },
];

export function ColorField({
  label,
  value,
  disabled,
  onChange,
}: {
  label: string;
  value: string;
  disabled: boolean;
  onChange: (hex: string) => void;
}) {
  const [prevValue, setPrevValue] = useState(value);
  const [draft, setDraft] = useState(value);
  const [invalid, setInvalid] = useState(false);
  const rafRef = useRef<number | null>(null);
  const pendingHex = useRef<string | null>(null);

  if (value !== prevValue) {
    setPrevValue(value);
    setDraft(value);
    setInvalid(false);
  }

  useEffect(
    () => () => {
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current);
    },
    [],
  );

  const scheduleColor = (nextHex: string) => {
    setDraft(nextHex);
    setInvalid(false);
    pendingHex.current = nextHex;
    if (rafRef.current !== null) return;
    rafRef.current = requestAnimationFrame(() => {
      rafRef.current = null;
      const hex = pendingHex.current;
      pendingHex.current = null;
      if (hex) onChange(hex);
    });
  };

  const commitDraft = () => {
    const normalized = normalizeHex(draft);
    if (normalized) {
      setDraft(normalized);
      setInvalid(false);
      if (normalized !== value) onChange(normalized);
    } else {
      setDraft(value);
      setInvalid(false);
    }
  };

  return (
    <div className="appearance-color-field">
      <label className="appearance-color-swatch">
        <span className="sr-only">{`${label} color picker`}</span>
        <input
          type="color"
          aria-label={`${label} color picker`}
          disabled={disabled}
          value={value}
          onChange={(event) => {
            const hex = normalizeHex(event.target.value);
            if (hex) scheduleColor(hex);
          }}
        />
      </label>
      <input
        type="text"
        className="appearance-color-hex"
        aria-label={`${label} hex`}
        aria-invalid={invalid || undefined}
        spellCheck={false}
        maxLength={7}
        disabled={disabled}
        value={draft}
        onChange={(event) => {
          const next = event.target.value;
          setDraft(next);
          setInvalid(next.trim().length > 0 && normalizeHex(next) === null);
        }}
        onBlur={commitDraft}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            commitDraft();
          } else if (event.key === "Escape") {
            setDraft(value);
            setInvalid(false);
          }
        }}
      />
    </div>
  );
}

export function AppearanceCodePreview() {
  return (
    <details className="appearance-preview">
      <summary className="appearance-preview__summary">
        <ChevronRight
          size={14}
          className="appearance-preview__chevron"
          aria-hidden="true"
        />
        Code Preview
      </summary>
      <div className="appearance-preview__box">
        <div className="appearance-preview__bar">
          <span>theme.ts</span>
          <span className="appearance-preview__badge">Accent</span>
        </div>
        <pre className="appearance-preview__code">
          <code>
            <span className="appearance-preview__ln">1</span>
            <span className="appearance-preview__cm">
              {"// Live palette preview\n"}
            </span>
            <span className="appearance-preview__ln">2</span>
            <span className="appearance-preview__kw">export function </span>
            <span className="appearance-preview__fn">greet</span>
            {"(name: "}
            <span className="appearance-preview__ty">string</span>
            {") {\n"}
            <span className="appearance-preview__ln">3</span>
            {"  "}
            <span className="appearance-preview__kw">return </span>
            <span className="appearance-preview__str">
              {"`Hello, ${name}!`"}
            </span>
            {";\n"}
            <span className="appearance-preview__ln">4</span>
            {"}"}
          </code>
        </pre>
      </div>
    </details>
  );
}
