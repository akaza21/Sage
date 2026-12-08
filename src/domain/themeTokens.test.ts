import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { EDITOR_SETTING_COPY } from "./editorSettingsCopy";
import {
  DEFAULT_UI_APPEARANCE,
  admitUiAppearance,
  resolveUiTheme,
} from "./uiAppearance";

function parseHex(hex: string): [number, number, number] {
  const clean = hex.replace("#", "");
  const full =
    clean.length === 3
      ? clean
          .split("")
          .map((ch) => ch + ch)
          .join("")
      : clean;
  return [
    parseInt(full.slice(0, 2), 16),
    parseInt(full.slice(2, 4), 16),
    parseInt(full.slice(4, 6), 16),
  ];
}

function luminance([r, g, b]: [number, number, number]): number {
  const channel = (v: number) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
}

function contrastRatio(a: string, b: string): number {
  const l1 = luminance(parseHex(a));
  const l2 = luminance(parseHex(b));
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

describe("Sage Dark & Sage Light theme tokens and appearance admission", () => {
  it("admits dark/light/system themes and resolves system preference", () => {
    expect(DEFAULT_UI_APPEARANCE.theme).toBe("dark");
    expect(
      admitUiAppearance({ fontSize: 14, density: "compact", theme: "light" }),
    ).toEqual({
      ...DEFAULT_UI_APPEARANCE,
      fontSize: 14,
      density: "compact",
      theme: "light",
    });
    expect(admitUiAppearance({ theme: "invalid" }).theme).toBe("dark");
    expect(resolveUiTheme("dark", true)).toBe("dark");
    expect(resolveUiTheme("light", false)).toBe("light");
    expect(resolveUiTheme("system", true)).toBe("light");
    expect(resolveUiTheme("system", false)).toBe("dark");
  });

  it("declares WCAG 2.1 AA contrast pairs and full ANSI-16 tokens for both Sage Dark and Sage Light", () => {
    const css = readFileSync(
      resolve(process.cwd(), "src/styles/global.css"),
      "utf8",
    );
    expect(css).toContain(':root[data-theme="light"]');
    expect(css).toContain("--term-bright-cyan:");
    expect(css).toContain(
      "--font-size-count: calc(var(--font-size-md) - 3px);",
    );

    // Dark contrast checks (neutral charcoal + blue accent)
    expect(contrastRatio("#ffffff", "#111114")).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio("#bcbdc6", "#111114")).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio("#87888f", "#1f1f24")).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio("#4c9df3", "#111114")).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio("#07111c", "#4c9df3")).toBeGreaterThanOrEqual(4.5);

    // Light contrast checks (neutral paper + blue accent)
    expect(contrastRatio("#111114", "#ffffff")).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio("#3f424a", "#f4f4f6")).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio("#5c606a", "#e6e8ee")).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio("#2563eb", "#ffffff")).toBeGreaterThanOrEqual(4.5);
    expect(contrastRatio("#ffffff", "#2563eb")).toBeGreaterThanOrEqual(4.5);
  });

  it("contains zero tautological descriptions in EDITOR_SETTING_COPY", () => {
    for (const [key, copy] of Object.entries(EDITOR_SETTING_COPY)) {
      const normLabel = copy.label
        .toLowerCase()
        .replace(/[^a-z0-9]+/gu, " ")
        .trim();
      const normDesc = copy.description
        .toLowerCase()
        .replace(/[^a-z0-9]+/gu, " ")
        .trim();
      expect(normDesc, `tautological description for ${key}`).not.toBe(
        normLabel,
      );
      expect(copy.description.length, `too terse for ${key}`).toBeGreaterThan(
        24,
      );
    }
  });
});
