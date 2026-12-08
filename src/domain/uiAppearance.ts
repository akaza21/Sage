export const UI_FONT_SIZES = [12, 13, 14, 15, 16, 18] as const;
export const UI_DENSITIES = ["comfortable", "compact"] as const;
export const UI_THEMES = ["system", "light", "dark"] as const;
export const UI_CONTRASTS = ["default", "strong"] as const;
export const UI_FONT_FAMILIES = [
  "googleSans",
  "system",
  "serif",
  "mono",
] as const;
export const CONVERSATION_STEPS = ["default", "verbose"] as const;
export const CONVERSATION_WIDTHS = [
  "narrow",
  "default",
  "wide",
  "fill",
] as const;

type UiFontSize = (typeof UI_FONT_SIZES)[number];
export type UiDensity = (typeof UI_DENSITIES)[number];
export type UiTheme = (typeof UI_THEMES)[number];
export type UiContrast = (typeof UI_CONTRASTS)[number];
export type UiFontFamily = (typeof UI_FONT_FAMILIES)[number];
export type ConversationSteps = (typeof CONVERSATION_STEPS)[number];
export type ConversationWidth = (typeof CONVERSATION_WIDTHS)[number];
export type ResolvedUiTheme = "dark" | "light";

export interface ThemeColors {
  preset: string;
  background: string;
  foreground: string;
  accent: string;
}

export interface UiAppearance {
  fontSize: UiFontSize;
  density: UiDensity;
  theme: UiTheme;
  contrast: UiContrast;
  fontFamily: UiFontFamily;
  conversationSteps: ConversationSteps;
  conversationWidth: ConversationWidth;
  showContextUsage: boolean;
  reducedMotion: boolean;
  darkTheme: ThemeColors;
  lightTheme: ThemeColors;
}

export const DEFAULT_DARK_THEME: ThemeColors = {
  preset: "onyx",
  background: "#070708",
  foreground: "#FFFFFF",
  accent: "#4C9DF3",
};

export const DEFAULT_LIGHT_THEME: ThemeColors = {
  preset: "default",
  background: "#FFFFFF",
  foreground: "#111114",
  accent: "#2563EB",
};

export const DEFAULT_UI_APPEARANCE: UiAppearance = {
  fontSize: 14,
  density: "comfortable",
  theme: "dark",
  contrast: "default",
  fontFamily: "googleSans",
  conversationSteps: "default",
  conversationWidth: "default",
  showContextUsage: true,
  reducedMotion: false,
  darkTheme: DEFAULT_DARK_THEME,
  lightTheme: DEFAULT_LIGHT_THEME,
};

const pick = <T>(list: readonly T[], value: unknown, fallback: T): T =>
  list.includes(value as T) ? (value as T) : fallback;

const asRecord = (v: unknown): Record<string, unknown> =>
  typeof v === "object" && v !== null ? (v as Record<string, unknown>) : {};

export function normalizeHex(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const hex = value
    .trim()
    .replace(/^#([0-9a-f])([0-9a-f])([0-9a-f])$/i, "#$1$1$2$2$3$3");
  return /^#[0-9a-f]{6}$/i.test(hex) ? hex.toUpperCase() : null;
}

export function isDefaultThemeColors(
  mode: ResolvedUiTheme,
  colors: ThemeColors,
): boolean {
  const base = mode === "light" ? DEFAULT_LIGHT_THEME : DEFAULT_DARK_THEME;
  return (
    colors.background.toUpperCase() === base.background &&
    colors.foreground.toUpperCase() === base.foreground &&
    colors.accent.toUpperCase() === base.accent
  );
}

function admitThemeColors(input: unknown, fallback: ThemeColors): ThemeColors {
  const s = asRecord(input);
  const rawPreset = typeof s.preset === "string" ? s.preset.trim() : "";
  const preset =
    rawPreset.length > 0 &&
    rawPreset.length <= 32 &&
    /^[A-Za-z0-9 _-]+$/.test(rawPreset)
      ? rawPreset
      : fallback.preset;
  return {
    preset,
    background: normalizeHex(s.background) ?? fallback.background,
    foreground: normalizeHex(s.foreground) ?? fallback.foreground,
    accent: normalizeHex(s.accent) ?? fallback.accent,
  };
}

export function resolveUiTheme(
  theme: UiTheme,
  prefersLight: boolean,
): ResolvedUiTheme {
  return theme === "system" ? (prefersLight ? "light" : "dark") : theme;
}

export function admitUiAppearance(input: unknown): UiAppearance {
  const s = asRecord(input);
  const d = DEFAULT_UI_APPEARANCE;
  return {
    fontSize: pick(UI_FONT_SIZES, s.fontSize, d.fontSize),
    density: pick(UI_DENSITIES, s.density, d.density),
    theme: pick(UI_THEMES, s.theme, d.theme),
    contrast: pick(UI_CONTRASTS, s.contrast, d.contrast),
    fontFamily: pick(UI_FONT_FAMILIES, s.fontFamily, d.fontFamily),
    conversationSteps: pick(
      CONVERSATION_STEPS,
      s.conversationSteps,
      d.conversationSteps,
    ),
    conversationWidth: pick(
      CONVERSATION_WIDTHS,
      s.conversationWidth,
      d.conversationWidth,
    ),
    showContextUsage:
      typeof s.showContextUsage === "boolean"
        ? s.showContextUsage
        : d.showContextUsage,
    reducedMotion:
      typeof s.reducedMotion === "boolean" ? s.reducedMotion : d.reducedMotion,
    darkTheme: admitThemeColors(s.darkTheme, DEFAULT_DARK_THEME),
    lightTheme: admitThemeColors(s.lightTheme, DEFAULT_LIGHT_THEME),
  };
}
