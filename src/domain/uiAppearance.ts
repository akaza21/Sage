export const UI_FONT_SIZES = [12, 13, 14, 16] as const;
export const UI_DENSITIES = ["comfortable", "compact"] as const;
export const UI_THEMES = ["dark", "light", "system"] as const;

export type UiFontSize = (typeof UI_FONT_SIZES)[number];
export type UiDensity = (typeof UI_DENSITIES)[number];
export type UiTheme = (typeof UI_THEMES)[number];
export type ResolvedUiTheme = "dark" | "light";

export interface UiAppearance {
  fontSize: UiFontSize;
  density: UiDensity;
  theme: UiTheme;
}

export const DEFAULT_UI_APPEARANCE: UiAppearance = {
  fontSize: 14,
  density: "comfortable",
  theme: "dark",
};

const pick = <T>(list: readonly T[], value: unknown, fallback: T): T =>
  list.includes(value as T) ? (value as T) : fallback;

export function resolveUiTheme(
  theme: UiTheme,
  prefersLight: boolean,
): ResolvedUiTheme {
  return theme === "system" ? (prefersLight ? "light" : "dark") : theme;
}

export function admitUiAppearance(input: unknown): UiAppearance {
  const s =
    typeof input === "object" && input !== null
      ? (input as Record<string, unknown>)
      : {};
  return {
    fontSize: pick(UI_FONT_SIZES, s.fontSize, DEFAULT_UI_APPEARANCE.fontSize),
    density: pick(UI_DENSITIES, s.density, DEFAULT_UI_APPEARANCE.density),
    theme: pick(UI_THEMES, s.theme, DEFAULT_UI_APPEARANCE.theme),
  };
}
