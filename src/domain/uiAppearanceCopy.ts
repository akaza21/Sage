import type {
  ConversationSteps,
  ConversationWidth,
  UiContrast,
  UiDensity,
  UiFontFamily,
  UiTheme,
} from "./uiAppearance";

const DENSITY_COPY: Record<UiDensity, { label: string; description: string }> =
  {
    comfortable: {
      label: "Comfortable",
      description: "Standard row heights and spacing across the workbench.",
    },
    compact: {
      label: "Compact",
      description: "Tighter rows and spacing so more fits on screen.",
    },
  };

const THEME_COPY: Record<UiTheme, { label: string; description: string }> = {
  system: {
    label: "System",
    description: "Follow your operating system appearance automatically.",
  },
  light: {
    label: "Light",
    description: "Clean light appearance.",
  },
  dark: {
    label: "Dark",
    description: "Default dark appearance.",
  },
};

const CONTRAST_COPY: Record<UiContrast, string> = {
  default: "Default",
  strong: "Strong",
};

const FONT_FAMILY_COPY: Record<UiFontFamily, string> = {
  googleSans: "Google Sans",
  system: "System",
  serif: "Serif",
  mono: "Monospace",
};

const STEPS_COPY: Record<ConversationSteps, string> = {
  default: "Default",
  verbose: "Verbose",
};

const WIDTH_COPY: Record<ConversationWidth, string> = {
  narrow: "Narrow",
  default: "Default",
  wide: "Wide",
  fill: "Fill",
};

export const uiDensityCopy = (density: UiDensity) => DENSITY_COPY[density];
export const uiThemeCopy = (theme: UiTheme) => THEME_COPY[theme];
export const uiContrastLabel = (contrast: UiContrast) =>
  CONTRAST_COPY[contrast];
export const uiFontFamilyLabel = (font: UiFontFamily) => FONT_FAMILY_COPY[font];
export const conversationStepsLabel = (steps: ConversationSteps) =>
  STEPS_COPY[steps];
export const conversationWidthLabel = (width: ConversationWidth) =>
  WIDTH_COPY[width];
