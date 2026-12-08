import { readFileSync } from "node:fs";
import path from "node:path";
import { deferred } from "../../../test/__tests__/factories";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  DEFAULT_SESSION_ACCESS_MODE,
  type SessionAccessModes,
} from "../../../domain/sessionAccessMode";
import { DEFAULT_UI_APPEARANCE } from "../../../domain/uiAppearance";
import {
  getWorkbenchPorts,
  resetWorkbenchPortsForTests,
} from "../../../ports/workbenchRuntime";
import { useSessionAccessModeStore } from "../../../shared/state/sessionAccessModeStore";
import { useUiAppearanceStore } from "../../../shared/state/uiAppearanceStore";

beforeEach(async () => {
  resetWorkbenchPortsForTests();
  await getPorts().settings.setSessionAccessModes({
    "binding-test": DEFAULT_SESSION_ACCESS_MODE,
  });
  await getPorts().settings.setUiAppearance(DEFAULT_UI_APPEARANCE);
  useSessionAccessModeStore.setState({
    modes: { "binding-test": DEFAULT_SESSION_ACCESS_MODE },
    ready: false,
    error: null,
  });
  useUiAppearanceStore.setState({
    appearance: DEFAULT_UI_APPEARANCE,
    ready: false,
    error: null,
  });
});

describe("session access mode store", () => {
  it("starts fail-closed and unready", () => {
    expect(useSessionAccessModeStore.getState().modes["binding-test"]).toBe(
      "readOnly",
    );
    expect(useSessionAccessModeStore.getState().ready).toBe(false);
  });

  it("restores the persisted mode through the settings port", async () => {
    await getPorts().settings.setSessionAccessModes({
      "binding-test": "workspaceWrite",
    });
    await useSessionAccessModeStore.getState().restore();
    expect(useSessionAccessModeStore.getState().modes["binding-test"]).toBe(
      "workspaceWrite",
    );
    expect(useSessionAccessModeStore.getState().ready).toBe(true);
    expect(useSessionAccessModeStore.getState().error).toBeNull();
  });

  it("ignores writes before the store is ready", async () => {
    const save = vi.spyOn(getPorts().settings, "setSessionAccessModes");
    useSessionAccessModeStore
      .getState()
      .setMode("binding-test", "workspaceWrite");
    expect(save).not.toHaveBeenCalled();
    expect(useSessionAccessModeStore.getState().modes["binding-test"]).toBe(
      "readOnly",
    );
  });

  it("writes through and keeps the optimistic value", async () => {
    await useSessionAccessModeStore.getState().restore();
    const save = vi.spyOn(getPorts().settings, "setSessionAccessModes");
    useSessionAccessModeStore.getState().setMode("binding-test", "ask");
    expect(useSessionAccessModeStore.getState().modes["binding-test"]).toBe(
      "ask",
    );
    expect(save).toHaveBeenCalledWith({ "binding-test": "ask" });
    await useSessionAccessModeStore.getState().settle();
    expect(await getPorts().settings.getSessionAccessModes()).toEqual({
      "binding-test": "ask",
    });
  });

  it("degrades an unknown persisted value instead of throwing", async () => {
    vi.spyOn(getPorts().settings, "getSessionAccessModes").mockResolvedValue(
      "elevated" as never,
    );
    await useSessionAccessModeStore.getState().restore();
    expect(useSessionAccessModeStore.getState().modes).toEqual({});
    expect(useSessionAccessModeStore.getState().ready).toBe(true);
  });

  it("surfaces a load failure without claiming readiness", async () => {
    vi.spyOn(getPorts().settings, "getSessionAccessModes").mockRejectedValue(
      new Error("nope"),
    );
    await useSessionAccessModeStore.getState().restore();
    expect(useSessionAccessModeStore.getState().ready).toBe(false);
    expect(useSessionAccessModeStore.getState().error).toBe(
      "Permission mode could not be loaded.",
    );
  });

  it("surfaces a save failure and reverts to the persisted value", async () => {
    await useSessionAccessModeStore.getState().restore();
    vi.spyOn(getPorts().settings, "setSessionAccessModes").mockRejectedValue(
      new Error("nope"),
    );
    useSessionAccessModeStore
      .getState()
      .setMode("binding-test", "workspaceWrite");
    await useSessionAccessModeStore.getState().settle();
    expect(useSessionAccessModeStore.getState().error).toBe(
      "Permission mode could not be saved.",
    );
    expect(useSessionAccessModeStore.getState().modes["binding-test"]).toBe(
      "readOnly",
    );
  });

  it("keeps the newest persisted choice when an older queued write fails", async () => {
    await useSessionAccessModeStore.getState().restore();
    failNthSessionAccessModeWrite(1);

    useSessionAccessModeStore
      .getState()
      .setMode("binding-test", "workspaceWrite");
    useSessionAccessModeStore.getState().setMode("binding-test", "ask");
    await useSessionAccessModeStore.getState().settle();

    expect(await getPorts().settings.getSessionAccessModes()).toEqual({
      "binding-test": "ask",
    });
    expect(useSessionAccessModeStore.getState().modes["binding-test"]).toBe(
      "ask",
    );
    expect(useSessionAccessModeStore.getState().error).toBeNull();
  });

  it("reverts a failed newest write to the last persisted value", async () => {
    await useSessionAccessModeStore.getState().restore();
    failNthSessionAccessModeWrite(1, 2);

    useSessionAccessModeStore.getState().setMode("binding-test", "ask");
    useSessionAccessModeStore
      .getState()
      .setMode("binding-test", "workspaceWrite");
    await useSessionAccessModeStore.getState().settle();

    expect(await getPorts().settings.getSessionAccessModes()).toEqual({
      "binding-test": "readOnly",
    });
    expect(useSessionAccessModeStore.getState().modes["binding-test"]).toBe(
      "readOnly",
    );
    expect(useSessionAccessModeStore.getState().error).toBe(
      "Permission mode could not be saved.",
    );
  });

  it("coalesces rapid choices into a bounded number of native writes", async () => {
    await useSessionAccessModeStore.getState().restore();
    const save = vi.spyOn(getPorts().settings, "setSessionAccessModes");

    useSessionAccessModeStore
      .getState()
      .setMode("binding-test", "workspaceWrite");
    useSessionAccessModeStore.getState().setMode("binding-test", "readOnly");
    useSessionAccessModeStore
      .getState()
      .setMode("binding-test", "workspaceWrite");
    useSessionAccessModeStore.getState().setMode("binding-test", "readOnly");
    useSessionAccessModeStore.getState().setMode("binding-test", "ask");
    await useSessionAccessModeStore.getState().settle();

    expect(save.mock.calls.length).toBeLessThanOrEqual(2);
    expect(save).toHaveBeenLastCalledWith({ "binding-test": "ask" });
    expect(await getPorts().settings.getSessionAccessModes()).toEqual({
      "binding-test": "ask",
    });
    expect(useSessionAccessModeStore.getState().modes["binding-test"]).toBe(
      "ask",
    );
  });

  it("settles true once the newest choice is persisted", async () => {
    await useSessionAccessModeStore.getState().restore();
    useSessionAccessModeStore
      .getState()
      .setMode("binding-test", "workspaceWrite");

    await expect(useSessionAccessModeStore.getState().settle()).resolves.toBe(
      true,
    );
  });

  it("settles false when the newest choice failed to persist", async () => {
    await useSessionAccessModeStore.getState().restore();
    failNthSessionAccessModeWrite(1);
    useSessionAccessModeStore
      .getState()
      .setMode("binding-test", "workspaceWrite");

    await expect(useSessionAccessModeStore.getState().settle()).resolves.toBe(
      false,
    );
  });

  it("settles only after an in-flight restore finishes", async () => {
    const load = deferred<SessionAccessModes>();
    vi.spyOn(getPorts().settings, "getSessionAccessModes").mockReturnValue(
      load.promise,
    );
    void useSessionAccessModeStore.getState().restore();

    let resolved = false;
    const settling = useSessionAccessModeStore
      .getState()
      .settle()
      .then((value) => {
        resolved = true;
        return value;
      });
    await Promise.resolve();
    expect(resolved).toBe(false);

    load.resolve({ "binding-test": "workspaceWrite" });
    await expect(settling).resolves.toBe(true);
    expect(useSessionAccessModeStore.getState().modes["binding-test"]).toBe(
      "workspaceWrite",
    );
  });

  it("settles false when the restore failed", async () => {
    vi.spyOn(getPorts().settings, "getSessionAccessModes").mockRejectedValue(
      new Error("nope"),
    );
    await useSessionAccessModeStore.getState().restore();

    await expect(useSessionAccessModeStore.getState().settle()).resolves.toBe(
      false,
    );
  });
});

describe("ui appearance store", () => {
  it("starts at the reference defaults", () => {
    expect(useUiAppearanceStore.getState().appearance).toEqual(
      DEFAULT_UI_APPEARANCE,
    );
  });

  it("restores and writes through the settings port", async () => {
    await useUiAppearanceStore.getState().restore();
    expect(useUiAppearanceStore.getState().ready).toBe(true);
    const updated = {
      ...DEFAULT_UI_APPEARANCE,
      fontSize: 16 as const,
      density: "compact" as const,
      theme: "light" as const,
    };
    useUiAppearanceStore.getState().setAppearance(updated);
    expect(useUiAppearanceStore.getState().appearance).toEqual(updated);
    await useUiAppearanceStore.getState().flush();
    expect(await getPorts().settings.getUiAppearance()).toEqual(updated);
  });

  it("admits an out-of-ramp persisted value to the default", async () => {
    vi.spyOn(getPorts().settings, "getUiAppearance").mockResolvedValue({
      fontSize: 11,
      density: "roomy",
      darkTheme: {
        preset: "bad;preset",
        background: "not-a-hex",
        foreground: "#fff",
        accent: "url(x)",
      },
    } as never);
    await useUiAppearanceStore.getState().restore();
    expect(useUiAppearanceStore.getState().appearance).toEqual(
      DEFAULT_UI_APPEARANCE,
    );
  });

  it("projects custom colors before sage:theme-change, clears on default fast path, and isolates dark/light", async () => {
    await useUiAppearanceStore.getState().restore();
    const observedAtEvent: {
      customTheme?: string;
      bg?: string;
      fg?: string;
      accent?: string;
      accentInk?: string;
      contrast?: string;
      width?: string;
      reducedMotion?: string;
    } = {};
    const onThemeChange = () => {
      const s = document.documentElement.style;
      observedAtEvent.customTheme =
        document.documentElement.dataset.customTheme;
      observedAtEvent.bg = s.getPropertyValue("--custom-bg");
      observedAtEvent.fg = s.getPropertyValue("--custom-fg");
      observedAtEvent.accent = s.getPropertyValue("--custom-accent");
      observedAtEvent.accentInk = s.getPropertyValue("--custom-accent-ink");
      observedAtEvent.contrast = document.documentElement.dataset.contrast;
      observedAtEvent.width = document.documentElement.dataset.chatWidth;
      observedAtEvent.reducedMotion =
        document.documentElement.dataset.reducedMotion;
    };
    window.addEventListener("sage:theme-change", onThemeChange);
    try {
      useUiAppearanceStore.getState().setAppearance({
        ...DEFAULT_UI_APPEARANCE,
        theme: "dark",
        contrast: "strong",
        fontFamily: "system",
        conversationWidth: "wide",
        reducedMotion: true,
        darkTheme: {
          preset: "nord",
          background: "#2E3440",
          foreground: "#ECEFF4",
          accent: "#EBCB8B",
        },
      });
      expect(observedAtEvent).toEqual({
        customTheme: "true",
        bg: "#2E3440",
        fg: "#ECEFF4",
        accent: "#EBCB8B",
        accentInk: "#07111C",
        contrast: "strong",
        width: "wide",
        reducedMotion: "true",
      });
      expect(document.documentElement.dataset.font).toBe("system");
      expect(localStorage.getItem("sage:resolved-bg")).toBe("#2E3440");

      // Switching to Light uses default light fast path without clobbering darkTheme.
      useUiAppearanceStore.getState().setAppearance({
        ...useUiAppearanceStore.getState().appearance,
        theme: "light",
        contrast: "default",
        fontFamily: "googleSans",
        conversationWidth: "default",
        reducedMotion: false,
      });
      expect(document.documentElement.dataset.customTheme).toBeUndefined();
      expect(
        document.documentElement.style.getPropertyValue("--custom-bg"),
      ).toBe("");
      expect(document.documentElement.dataset.font).toBeUndefined();
      expect(document.documentElement.dataset.chatWidth).toBeUndefined();
      expect(localStorage.getItem("sage:resolved-bg")).toBeNull();
      expect(useUiAppearanceStore.getState().appearance.darkTheme.preset).toBe(
        "nord",
      );
    } finally {
      window.removeEventListener("sage:theme-change", onThemeChange);
    }
  });

  it("keeps the newest persisted appearance when an older queued write fails", async () => {
    await useUiAppearanceStore.getState().restore();
    failNthUiAppearanceWrite(1);

    useUiAppearanceStore.getState().setAppearance({
      ...DEFAULT_UI_APPEARANCE,
      fontSize: 12,
      density: "compact",
      theme: "dark",
    });
    const finalAppearance = {
      ...DEFAULT_UI_APPEARANCE,
      fontSize: 16 as const,
      density: "comfortable" as const,
      theme: "light" as const,
    };
    useUiAppearanceStore.getState().setAppearance(finalAppearance);
    await useUiAppearanceStore.getState().flush();

    expect(await getPorts().settings.getUiAppearance()).toEqual(
      finalAppearance,
    );
    expect(useUiAppearanceStore.getState().appearance).toEqual(finalAppearance);
    expect(useUiAppearanceStore.getState().error).toBeNull();
  });

  it("reverts a failed newest appearance write to the last persisted value", async () => {
    await useUiAppearanceStore.getState().restore();
    failNthUiAppearanceWrite(1, 2);

    useUiAppearanceStore.getState().setAppearance({
      ...DEFAULT_UI_APPEARANCE,
      fontSize: 12,
      density: "compact",
      theme: "dark",
    });
    useUiAppearanceStore.getState().setAppearance({
      ...DEFAULT_UI_APPEARANCE,
      fontSize: 16,
      density: "comfortable",
      theme: "system",
    });
    await useUiAppearanceStore.getState().flush();

    expect(await getPorts().settings.getUiAppearance()).toEqual(
      DEFAULT_UI_APPEARANCE,
    );
    expect(useUiAppearanceStore.getState().appearance).toEqual(
      DEFAULT_UI_APPEARANCE,
    );
    expect(useUiAppearanceStore.getState().error).toBe(
      "Appearance settings could not be saved.",
    );
  });

  it("derives the shell font-size scale from --font-size-md so Interface font size scales sidebar, nav, and title bar", async () => {
    await useUiAppearanceStore.getState().restore();
    useUiAppearanceStore.getState().setAppearance({
      ...DEFAULT_UI_APPEARANCE,
      fontSize: 18,
    });
    expect(
      document.documentElement.style.getPropertyValue("--font-size-md"),
    ).toBe("18px");
    const globalCss = readFileSync(
      path.resolve(process.cwd(), "src/styles/global.css"),
      "utf8",
    );
    for (const token of [
      "--font-size-2xs",
      "--font-size-xs",
      "--font-size-sm",
      "--font-size-lg",
      "--font-size-heading",
      "--font-size-xl",
      "--font-size-2xl",
    ]) {
      expect(globalCss).toMatch(
        new RegExp(`${token}:\\s*calc\\(var\\(--font-size-md\\)`),
      );
    }
  });
});

function getPorts() {
  return getWorkbenchPorts();
}

function failNthSessionAccessModeWrite(...failed: number[]) {
  const settings = getPorts().settings;
  const write = settings.setSessionAccessModes.bind(settings);
  let call = 0;
  vi.spyOn(settings, "setSessionAccessModes").mockImplementation((mode) => {
    call += 1;
    return failed.includes(call)
      ? Promise.reject(new Error("native write failed"))
      : write(mode);
  });
}

function failNthUiAppearanceWrite(...failed: number[]) {
  const settings = getPorts().settings;
  const write = settings.setUiAppearance.bind(settings);
  let call = 0;
  vi.spyOn(settings, "setUiAppearance").mockImplementation((appearance) => {
    call += 1;
    return failed.includes(call)
      ? Promise.reject(new Error("native write failed"))
      : write(appearance);
  });
}
