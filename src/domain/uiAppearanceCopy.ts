import type { UiDensity, UiTheme } from "./uiAppearance";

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
  dark: {
    label: "Dark",
    description: "Sage Dark mineral-slate palette.",
  },
  light: {
    label: "Light",
    description: "Sage Light studio-paper palette.",
  },
  system: {
    label: "System",
    description: "Follow your operating system appearance automatically.",
  },
};

export function uiDensityCopy(density: UiDensity) {
  return DENSITY_COPY[density];
}

export function uiThemeCopy(theme: UiTheme) {
  return THEME_COPY[theme];
}
