import { create } from "zustand";
import {
  DEFAULT_UI_APPEARANCE,
  admitUiAppearance,
  isDefaultThemeColors,
  resolveUiTheme,
  type ResolvedUiTheme,
  type ThemeColors,
  type UiAppearance,
} from "../domain/uiAppearance";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { createSettingWriter } from "./settingWriteQueue";

export const RESOLVED_THEME_STORAGE_KEY = "sage:resolved-theme";
export const RESOLVED_BG_STORAGE_KEY = "sage:resolved-bg";

const appearanceError = (verb: string) =>
  `Appearance settings could not be ${verb}.`;

interface UiAppearanceStore {
  appearance: UiAppearance;
  ready: boolean;
  error: string | null;
  restore: () => Promise<void>;
  flush: () => Promise<void>;
  setAppearance: (appearance: UiAppearance) => void;
}

const writes = createSettingWriter<UiAppearance>(DEFAULT_UI_APPEARANCE);
let detachSystem: (() => void) | null = null;

function accentInk(hex: string): string {
  const w = [0.2126, 0.7152, 0.0722];
  let sum = 0;
  for (let i = 0; i < 3; i += 1) {
    const ch = parseInt(hex.slice(1 + i * 2, 3 + i * 2), 16) / 255;
    sum += w[i]! * (ch <= 0.04045 ? ch / 12.92 : ((ch + 0.055) / 1.055) ** 2.4);
  }
  return sum > 0.36 ? "#07111C" : "#FFFFFF";
}

function applyThemeColors(
  d: HTMLElement,
  resolved: ResolvedUiTheme,
  colors: ThemeColors,
): string | null {
  const s = d.style;
  if (isDefaultThemeColors(resolved, colors)) {
    delete d.dataset.customTheme;
    for (const k of [
      "--custom-bg",
      "--custom-fg",
      "--custom-accent",
      "--custom-accent-ink",
    ])
      s.removeProperty(k);
    return null;
  }
  d.dataset.customTheme = "true";
  s.setProperty("--custom-bg", colors.background);
  s.setProperty("--custom-fg", colors.foreground);
  s.setProperty("--custom-accent", colors.accent);
  s.setProperty("--custom-accent-ink", accentInk(colors.accent));
  return colors.background;
}

function applyResolvedTheme(
  resolved: ResolvedUiTheme,
  appearance: UiAppearance,
) {
  const d = document.documentElement;
  d.style.removeProperty("background");
  d.dataset.theme = d.style.colorScheme = resolved;
  const customBg = applyThemeColors(
    d,
    resolved,
    resolved === "light" ? appearance.lightTheme : appearance.darkTheme,
  );
  try {
    localStorage.setItem(RESOLVED_THEME_STORAGE_KEY, resolved);
    if (customBg) localStorage.setItem(RESOLVED_BG_STORAGE_KEY, customBg);
    else localStorage.removeItem(RESOLVED_BG_STORAGE_KEY);
  } catch {
    // Storage may be unavailable in restricted contexts.
  }
  window.dispatchEvent(
    new CustomEvent("sage:theme-change", { detail: { theme: resolved } }),
  );
}

export const useUiAppearanceStore = create<UiAppearanceStore>((set, get) => ({
  appearance: DEFAULT_UI_APPEARANCE,
  ready: false,
  error: null,
  restore: async () => {
    try {
      const appearance = admitUiAppearance(
        await getWorkbenchPorts().settings.getUiAppearance(),
      );
      writes.persisted(appearance);
      set({ appearance, ready: true, error: null });
      projectUiAppearance(appearance);
    } catch {
      set({ ready: false, error: appearanceError("loaded") });
    }
  },
  flush: () => writes.idle(),
  setAppearance: (appearance) => {
    if (!get().ready) return;
    const admitted = admitUiAppearance(appearance);
    set({ appearance: admitted, error: null });
    writes.write(
      admitted,
      (v) => getWorkbenchPorts().settings.setUiAppearance(v),
      (persisted) =>
        set({ appearance: persisted, error: appearanceError("saved") }),
    );
  },
}));

useUiAppearanceStore.subscribe(({ appearance }, prev) => {
  if (appearance !== prev.appearance) projectUiAppearance(appearance);
});

const setAttr = (d: HTMLElement, key: string, value: string | null) => {
  if (value) d.dataset[key] = value;
  else delete d.dataset[key];
};

export function projectUiAppearance(appearance: UiAppearance) {
  const d = document.documentElement;
  const s = d.style;
  s.setProperty("--font-size-md", `${appearance.fontSize}px`);
  const h = appearance.density === "compact" ? "28px" : "32px";
  s.setProperty("--row-height-default", h);
  s.setProperty("--control-height-default", h);
  setAttr(
    d,
    "font",
    appearance.fontFamily === "googleSans" ? null : appearance.fontFamily,
  );
  setAttr(
    d,
    "chatWidth",
    appearance.conversationWidth === "default"
      ? null
      : appearance.conversationWidth,
  );
  setAttr(d, "contrast", appearance.contrast === "strong" ? "strong" : null);
  setAttr(d, "reducedMotion", appearance.reducedMotion ? "true" : null);

  detachSystem?.();
  detachSystem = null;
  const mq = window.matchMedia?.("(prefers-color-scheme: light)") ?? null;
  applyResolvedTheme(
    resolveUiTheme(appearance.theme, Boolean(mq?.matches)),
    appearance,
  );
  if (appearance.theme === "system" && mq) {
    const onChange = () =>
      applyResolvedTheme(resolveUiTheme("system", mq.matches), appearance);
    mq.addEventListener("change", onChange);
    detachSystem = () => mq.removeEventListener("change", onChange);
  }
}
