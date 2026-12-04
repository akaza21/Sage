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

const isUiFontSize = (v: unknown): v is UiFontSize =>
  UI_FONT_SIZES.some((s) => s === v);
const isUiDensity = (v: unknown): v is UiDensity =>
  UI_DENSITIES.some((d) => d === v);
const isUiTheme = (v: unknown): v is UiTheme => UI_THEMES.some((t) => t === v);

export function resolveUiTheme(
  theme: UiTheme,
  prefersLight: boolean,
): ResolvedUiTheme {
  return theme === "system" ? (prefersLight ? "light" : "dark") : theme;
}

export function admitUiAppearance(input: unknown): UiAppearance {
  const source: Record<string, unknown> =
    typeof input === "object" && input !== null
      ? (input as Record<string, unknown>)
      : {};
  return {
    fontSize: isUiFontSize(source.fontSize)
      ? source.fontSize
      : DEFAULT_UI_APPEARANCE.fontSize,
    density: isUiDensity(source.density)
      ? source.density
      : DEFAULT_UI_APPEARANCE.density,
    theme: isUiTheme(source.theme) ? source.theme : DEFAULT_UI_APPEARANCE.theme,
  };
}
