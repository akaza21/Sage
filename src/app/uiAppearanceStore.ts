import { create } from "zustand";
import {
  DEFAULT_UI_APPEARANCE,
  admitUiAppearance,
  resolveUiTheme,
  type ResolvedUiTheme,
  type UiAppearance,
} from "../domain/uiAppearance";
import { getWorkbenchPorts } from "../ports/workbenchRuntime";
import { createSettingWriter } from "./settingWriteQueue";

export const RESOLVED_THEME_STORAGE_KEY = "sage:resolved-theme";

const LOAD_FAILURE = "Appearance settings could not be loaded.";
const SAVE_FAILURE = "Appearance settings could not be saved.";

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

function applyResolvedTheme(resolved: ResolvedUiTheme) {
  const d = document.documentElement;
  d.dataset.theme = d.style.colorScheme = resolved;
  try {
    localStorage.setItem(RESOLVED_THEME_STORAGE_KEY, resolved);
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
      set({ ready: false, error: LOAD_FAILURE });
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
      (persisted) => set({ appearance: persisted, error: SAVE_FAILURE }),
    );
  },
}));

useUiAppearanceStore.subscribe(({ appearance }, prev) => {
  if (appearance !== prev.appearance) projectUiAppearance(appearance);
});

export function projectUiAppearance(appearance: UiAppearance) {
  const style = document.documentElement.style;
  style.setProperty("--font-size-md", `${appearance.fontSize}px`);
  const h = appearance.density === "compact" ? "28px" : "32px";
  style.setProperty("--row-height-default", h);
  style.setProperty("--control-height-default", h);
  detachSystem?.();
  detachSystem = null;
  const mq = window.matchMedia?.("(prefers-color-scheme: light)") ?? null;
  applyResolvedTheme(resolveUiTheme(appearance.theme, Boolean(mq?.matches)));
  if (appearance.theme === "system" && mq) {
    const onChange = () =>
      applyResolvedTheme(resolveUiTheme("system", mq.matches));
    mq.addEventListener("change", onChange);
    detachSystem = () => mq.removeEventListener("change", onChange);
  }
}
