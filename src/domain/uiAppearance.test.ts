import { describe, expect, it } from "vitest";

import {
  DEFAULT_UI_APPEARANCE,
  UI_DENSITIES,
  UI_FONT_SIZES,
  UI_THEMES,
  admitUiAppearance,
  normalizeHex,
  resolveUiTheme,
} from "./uiAppearance";
import { uiDensityCopy, uiThemeCopy } from "./uiAppearanceCopy";

describe("ui appearance", () => {
  it("offers the bounded font size, density, and theme ramps", () => {
    expect([...UI_FONT_SIZES]).toEqual([12, 13, 14, 15, 16, 18]);
    expect([...UI_DENSITIES]).toEqual(["comfortable", "compact"]);
    expect([...UI_THEMES]).toEqual(["system", "light", "dark"]);
  });

  it("defaults to the reference body size at comfortable density and dark theme", () => {
    expect(DEFAULT_UI_APPEARANCE).toMatchObject({
      fontSize: 14,
      density: "comfortable",
      theme: "dark",
      contrast: "default",
      fontFamily: "googleSans",
      conversationSteps: "default",
      conversationWidth: "default",
      showContextUsage: true,
      reducedMotion: false,
    });
  });

  it("degrades unknown values to the default instead of throwing", () => {
    expect(
      admitUiAppearance({ fontSize: 11, density: "roomy", theme: "sepia" }),
    ).toEqual(DEFAULT_UI_APPEARANCE);
    expect(admitUiAppearance(null)).toEqual(DEFAULT_UI_APPEARANCE);
    expect(admitUiAppearance(undefined)).toEqual(DEFAULT_UI_APPEARANCE);
    expect(normalizeHex("#abc")).toBe("#AABBCC");
    expect(normalizeHex("invalid")).toBeNull();
  });

  it("keeps admitted values and resolves system theme", () => {
    expect(
      admitUiAppearance({ fontSize: 16, density: "compact", theme: "light" }),
    ).toEqual({
      ...DEFAULT_UI_APPEARANCE,
      fontSize: 16,
      density: "compact",
      theme: "light",
    });
    expect(resolveUiTheme("dark", true)).toBe("dark");
    expect(resolveUiTheme("light", false)).toBe("light");
    expect(resolveUiTheme("system", true)).toBe("light");
    expect(resolveUiTheme("system", false)).toBe("dark");
  });

  it("names each density and theme for the Appearance page", () => {
    expect(uiDensityCopy("comfortable").label).toBe("Comfortable");
    expect(uiDensityCopy("compact").label).toBe("Compact");
    expect(uiDensityCopy("compact").description).toMatch(/row/i);
    expect(uiThemeCopy("dark").label).toBe("Dark");
    expect(uiThemeCopy("light").label).toBe("Light");
    expect(uiThemeCopy("system").label).toBe("System");
  });
});
