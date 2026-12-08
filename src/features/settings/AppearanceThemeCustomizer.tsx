import { useSyncExternalStore } from "react";
import { useUiAppearanceStore } from "../../shared/state/uiAppearanceStore";
import {
  CONVERSATION_STEPS,
  CONVERSATION_WIDTHS,
  DEFAULT_DARK_THEME,
  DEFAULT_LIGHT_THEME,
  UI_CONTRASTS,
  UI_DENSITIES,
  UI_FONT_FAMILIES,
  UI_FONT_SIZES,
  UI_THEMES,
  isDefaultThemeColors,
  resolveUiTheme,
  type ThemeColors,
} from "../../domain/uiAppearance";
import {
  conversationStepsLabel,
  conversationWidthLabel,
  uiContrastLabel,
  uiDensityCopy,
  uiFontFamilyLabel,
  uiThemeCopy,
} from "../../domain/uiAppearanceCopy";
import { Notice } from "../../ui/Notice";
import { ChevronRight } from "../../ui/leanIcons";
import { SettingsRow } from "./SettingsRow";
import {
  AppearanceCodePreview,
  ColorField,
  DARK_PRESETS,
  LIGHT_PRESETS,
  SegmentedRow,
  THEME_ICONS,
} from "./appearancePresets";
import "./appearance-customizer.css";

function subscribeColorScheme(cb: () => void) {
  const mq = window.matchMedia?.("(prefers-color-scheme: light)");
  if (!mq) return () => {};
  mq.addEventListener("change", cb);
  return () => mq.removeEventListener("change", cb);
}

const getPrefersLight = () =>
  Boolean(window.matchMedia?.("(prefers-color-scheme: light)").matches);

export default function AppearanceThemeCustomizer() {
  const appearance = useUiAppearanceStore((state) => state.appearance);
  const ready = useUiAppearanceStore((state) => state.ready);
  const error = useUiAppearanceStore((state) => state.error);
  const setAppearance = useUiAppearanceStore((state) => state.setAppearance);
  const restore = useUiAppearanceStore((state) => state.restore);
  const disabled = !ready;

  const prefersLight = useSyncExternalStore(
    subscribeColorScheme,
    getPrefersLight,
    () => false,
  );
  const mode = resolveUiTheme(appearance.theme, prefersLight);
  const colors =
    mode === "light" ? appearance.lightTheme : appearance.darkTheme;
  const presets = mode === "light" ? LIGHT_PRESETS : DARK_PRESETS;
  const matched = presets.find(
    (p) =>
      p.background === colors.background &&
      p.foreground === colors.foreground &&
      p.accent === colors.accent,
  );
  const presetValue = matched ? matched.preset : "custom";
  const isDefault = isDefaultThemeColors(mode, colors);

  const setColors = (nextColors: ThemeColors) =>
    setAppearance(
      mode === "light"
        ? { ...appearance, lightTheme: nextColors }
        : { ...appearance, darkTheme: nextColors },
    );

  const updateColor = (
    key: "background" | "foreground" | "accent",
    hex: string,
  ) => {
    const next = { ...colors, [key]: hex };
    const hit = presets.find(
      (p) =>
        p.background === next.background &&
        p.foreground === next.foreground &&
        p.accent === next.accent,
    );
    setColors({ ...next, preset: hit ? hit.preset : "custom" });
  };

  return (
    <div className="appearance-settings">
      <section className="appearance-section" aria-label="Chat">
        <h3>Chat</h3>
        <div className="agent-settings__card">
          <SegmentedRow
            title="Conversation steps"
            description="Choose how much detail is shown during a conversation."
            options={CONVERSATION_STEPS}
            value={appearance.conversationSteps}
            disabled={disabled}
            label={conversationStepsLabel}
            onChange={(conversationSteps) =>
              setAppearance({ ...appearance, conversationSteps })
            }
          />
        </div>
      </section>

      <section className="appearance-section" aria-label="Appearance">
        <h3>Appearance</h3>
        <div className="agent-settings__card">
          <SegmentedRow
            title="Theme"
            description={uiThemeCopy(appearance.theme).description}
            options={UI_THEMES}
            value={appearance.theme}
            disabled={disabled}
            label={(theme) => {
              const Icon = THEME_ICONS[theme];
              return (
                <>
                  <Icon size={14} aria-hidden="true" />
                  <span>{uiThemeCopy(theme).label}</span>
                </>
              );
            }}
            onChange={(theme) => setAppearance({ ...appearance, theme })}
          />
          <SegmentedRow
            title="Contrast"
            options={UI_CONTRASTS}
            value={appearance.contrast}
            disabled={disabled}
            label={uiContrastLabel}
            onChange={(contrast) => setAppearance({ ...appearance, contrast })}
          />
          <SettingsRow title="Font">
            <select
              className="select"
              aria-label="Font"
              disabled={disabled}
              value={appearance.fontFamily}
              onChange={(event) => {
                const fontFamily = UI_FONT_FAMILIES.find(
                  (f) => f === event.target.value,
                );
                if (fontFamily) setAppearance({ ...appearance, fontFamily });
              }}
            >
              {UI_FONT_FAMILIES.map((font) => (
                <option key={font} value={font}>
                  {uiFontFamilyLabel(font)}
                </option>
              ))}
            </select>
          </SettingsRow>
          <SettingsRow
            title="Interface font size"
            description="Adjust interface and chat text, not the code editor."
          >
            <select
              className="select"
              aria-label="Interface font size"
              disabled={disabled}
              value={appearance.fontSize}
              onChange={(event) => {
                const fontSize = UI_FONT_SIZES.find(
                  (size) => size === Number(event.target.value),
                );
                if (fontSize) setAppearance({ ...appearance, fontSize });
              }}
            >
              {UI_FONT_SIZES.map((size) => (
                <option key={size} value={size}>
                  {size}px
                </option>
              ))}
            </select>
          </SettingsRow>
          <SettingsRow
            title="Interface density"
            description={uiDensityCopy(appearance.density).description}
          >
            <select
              className="select"
              aria-label="Interface density"
              disabled={disabled}
              value={appearance.density}
              onChange={(event) => {
                const density = UI_DENSITIES.find(
                  (item) => item === event.target.value,
                );
                if (density) setAppearance({ ...appearance, density });
              }}
            >
              {UI_DENSITIES.map((density) => (
                <option key={density} value={density}>
                  {uiDensityCopy(density).label}
                </option>
              ))}
            </select>
          </SettingsRow>
        </div>
      </section>

      <section
        className="appearance-section"
        aria-label={mode === "light" ? "Light Theme" : "Dark Theme"}
      >
        <div className="appearance-section__head">
          <h3>{mode === "light" ? "Light Theme" : "Dark Theme"}</h3>
          {!isDefault ? (
            <button
              type="button"
              className="agent-settings__action"
              disabled={disabled}
              onClick={() =>
                setColors(
                  mode === "light" ? DEFAULT_LIGHT_THEME : DEFAULT_DARK_THEME,
                )
              }
            >
              Reset
            </button>
          ) : null}
        </div>
        <div className="agent-settings__card">
          <SettingsRow title="Preset">
            <select
              className="select"
              aria-label="Preset"
              disabled={disabled}
              value={presetValue}
              onChange={(event) => {
                const found = presets.find(
                  (p) => p.preset === event.target.value,
                );
                if (found) {
                  setColors({
                    preset: found.preset,
                    background: found.background,
                    foreground: found.foreground,
                    accent: found.accent,
                  });
                }
              }}
            >
              {presets.map((p) => (
                <option key={p.preset} value={p.preset}>
                  {p.label}
                </option>
              ))}
              {presetValue === "custom" ? (
                <option value="custom">Custom</option>
              ) : null}
            </select>
          </SettingsRow>
          <SettingsRow title="Background">
            <ColorField
              label="Background"
              value={colors.background}
              disabled={disabled}
              onChange={(hex) => updateColor("background", hex)}
            />
          </SettingsRow>
          <SettingsRow title="Foreground">
            <ColorField
              label="Foreground"
              value={colors.foreground}
              disabled={disabled}
              onChange={(hex) => updateColor("foreground", hex)}
            />
          </SettingsRow>
          <SettingsRow title="Accent">
            <ColorField
              label="Accent"
              value={colors.accent}
              disabled={disabled}
              onChange={(hex) => updateColor("accent", hex)}
            />
          </SettingsRow>
          <AppearanceCodePreview />
        </div>
      </section>

      <details className="appearance-disclosure">
        <summary className="appearance-disclosure__summary">
          <ChevronRight
            size={14}
            className="appearance-disclosure__chevron"
            aria-hidden="true"
          />
          Advanced Settings
        </summary>
        <div className="appearance-disclosure__body">
          <section className="appearance-section" aria-label="Chat Layout">
            <h4>Chat Layout</h4>
            <div className="agent-settings__card">
              <SegmentedRow
                title="Conversation width"
                options={CONVERSATION_WIDTHS}
                value={appearance.conversationWidth}
                disabled={disabled}
                label={conversationWidthLabel}
                onChange={(conversationWidth) =>
                  setAppearance({ ...appearance, conversationWidth })
                }
              />
              <SettingsRow
                title="Context and quota indicator"
                description="Show context usage and quota next to the send button."
              >
                <input
                  className="switch"
                  type="checkbox"
                  role="switch"
                  aria-label="Context and quota indicator"
                  checked={appearance.showContextUsage}
                  disabled={disabled}
                  onChange={(event) =>
                    setAppearance({
                      ...appearance,
                      showContextUsage: event.target.checked,
                    })
                  }
                />
              </SettingsRow>
            </div>
          </section>

          <section className="appearance-section" aria-label="Accessibility">
            <h4>Accessibility</h4>
            <div className="agent-settings__card">
              <SettingsRow
                title="Reduce motion"
                description="Minimize interface transitions and animations."
              >
                <input
                  className="switch"
                  type="checkbox"
                  role="switch"
                  aria-label="Reduce motion"
                  checked={appearance.reducedMotion}
                  disabled={disabled}
                  onChange={(event) =>
                    setAppearance({
                      ...appearance,
                      reducedMotion: event.target.checked,
                    })
                  }
                />
              </SettingsRow>
            </div>
          </section>
        </div>
      </details>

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
    </div>
  );
}
