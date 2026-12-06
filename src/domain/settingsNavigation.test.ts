import { describe, expect, it } from "vitest";

import { KEYMAP_BINDINGS } from "./keymapRegistry";
import {
  SETTINGS_KEYMAP_BINDINGS,
  SETTINGS_PAGES,
  admitSettingsPageId,
  matchingSettingsEntryIds,
  pagesWithMatches,
} from "./settingsNavigation";

describe("settings navigation", () => {
  it("describes every shortcut the Keyboard page lists", () => {
    expect(
      SETTINGS_KEYMAP_BINDINGS.filter(
        (binding) => !binding.description.trim(),
      ).map((binding) => binding.id),
    ).toEqual([]);
    expect(SETTINGS_KEYMAP_BINDINGS.map((binding) => binding.id)).toEqual(
      expect.arrayContaining(KEYMAP_BINDINGS.map((binding) => binding.id)),
    );
  });

  it("lists all ten unified Settings pages in order", () => {
    expect(SETTINGS_PAGES.map((page) => page.id)).toEqual([
      "appearance",
      "editor",
      "keyboard",
      "harnesses",
      "chats",
      "voice",
      "browser",
      "passwords",
      "resources",
      "data",
    ]);
  });

  it("admits Resources in unified Settings and finds its entries", () => {
    expect(admitSettingsPageId("resources")).toBe("resources");
    expect(admitSettingsPageId("Resources")).toBe("resources");
    expect(pagesWithMatches("process tree")).toEqual(new Set(["resources"]));
    expect(matchingSettingsEntryIds("cpu", "resources")).toEqual(
      new Set([
        "resources.footprint",
        "resources.timeline",
        "resources.processes",
      ]),
    );
  });

  it("admits Passwords in unified Settings and filters its rows", () => {
    expect(admitSettingsPageId("passwords")).toBe("passwords");
    expect(pagesWithMatches("csv")).toEqual(new Set(["passwords"]));
    expect(matchingSettingsEntryIds("delete all", "passwords")).toEqual(
      new Set(["passwords.deleteAll"]),
    );
  });

  it("admits Browser in unified Settings and finds its rows by their labels", () => {
    expect(admitSettingsPageId("browser")).toBe("browser");
    expect(pagesWithMatches("full url")).toEqual(new Set(["browser"]));
    expect(matchingSettingsEntryIds("address bar", "browser")).toEqual(
      new Set(["browser.showFullUrl"]),
    );
    expect(matchingSettingsEntryIds("cdp", "browser")).toEqual(
      new Set(["browser.developerMode"]),
    );
    expect(matchingSettingsEntryIds("cache", "browser")).toEqual(
      new Set(["browser.clearData"]),
    );
  });

  it("admits a known page id and falls back to the first page otherwise", () => {
    expect(admitSettingsPageId("keyboard")).toBe("keyboard");
    expect(admitSettingsPageId("nope")).toBe("appearance");
    expect(admitSettingsPageId(null)).toBe("appearance");
  });

  it("treats a blank query as matching every entry on a page", () => {
    const ids = matchingSettingsEntryIds("   ", "editor");
    expect(ids).toEqual(
      new Set(
        SETTINGS_PAGES.find((page) => page.id === "editor")?.entries.map(
          (entry) => entry.id,
        ),
      ),
    );
  });

  it("matches an entry on its label, description and keywords", () => {
    expect(matchingSettingsEntryIds("tab size", "editor")).toContain(
      "editor.tabSize",
    );
    expect(matchingSettingsEntryIds("indentation", "editor")).toContain(
      "editor.tabSize",
    );
    expect(matchingSettingsEntryIds("TAB SIZE", "editor")).toContain(
      "editor.tabSize",
    );
  });

  it("excludes entries the query does not describe", () => {
    expect(matchingSettingsEntryIds("tab size", "editor")).not.toContain(
      "editor.wordWrap",
    );
  });

  it("reports which pages still have matches so search spans the nav", () => {
    expect(pagesWithMatches("tab size")).toEqual(new Set(["editor"]));
    expect(pagesWithMatches("")).toEqual(
      new Set(SETTINGS_PAGES.map((page) => page.id)),
    );
  });

  it("reports no pages when nothing anywhere matches", () => {
    expect(pagesWithMatches("zzzznomatch")).toEqual(new Set());
  });

  it("finds the save shortcut from the Keyboard page", () => {
    expect(matchingSettingsEntryIds("save", "keyboard")).toContain("save");
  });

  it("lists Agent and chat shortcuts on the one Keyboard page", () => {
    const ids = matchingSettingsEntryIds("", "keyboard");
    expect(ids).toContain("openSettings");
    expect(ids).toContain("chat.findInChat");
    expect(ids).toContain("sendMessage");
  });
});

describe("Quick Open shortcut", () => {
  it("is listed on the Keyboard page now that Quick Open exists", () => {
    expect(matchingSettingsEntryIds("quick open", "keyboard")).toContain(
      "quickOpen",
    );
  });
});
