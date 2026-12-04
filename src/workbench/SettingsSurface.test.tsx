import { useAgentSettingsState } from "../features/settings/agentSettingsState";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useEditorSettingsStore } from "../app/editorSettingsStore";
import { useSettingsPageRequest } from "../app/settingsPageRequest";
import { DEFAULT_EDITOR_SETTINGS } from "../domain/editorSettingsCatalogue";
import { SettingsSurface } from "./SettingsSurface";
import { getWarning } from "../test/notice";

const initial = useEditorSettingsStore.getState();

beforeEach(() => {
  useEditorSettingsStore.setState({
    persistenceClosing: false,
    persistenceReady: true,
    persistencePhase: "idle",
  });
});

afterEach(() => {
  cleanup();
  useSettingsPageRequest.setState({ page: null });
  useAgentSettingsState.getState().close();
  useEditorSettingsStore.setState(initial, true);
  vi.restoreAllMocks();
});

async function renderSettings() {
  render(<SettingsSurface />);
  await screen.findByRole("navigation", { name: "Settings pages" });
}

describe("SettingsSurface", () => {
  it("lists all unified settings pages and opens Editor first", async () => {
    await renderSettings();
    const nav = screen.getByRole("navigation", { name: "Settings pages" });
    expect(
      within(nav)
        .getAllByRole("tab")
        .map((tab) => tab.textContent),
    ).toEqual([
      "Appearance",
      "Editor",
      "Keyboard Shortcuts",
      "Harnesses",
      "Chats",
      "Voice",
      "Browser",
      "Passwords",
      "Data",
    ]);
    expect(within(nav).getByRole("tab", { name: "Editor" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(
      await screen.findByRole("heading", { name: "Editor Appearance" }),
    ).toBeInTheDocument();
  });

  it("opens on a requested page and follows a request while open", async () => {
    useSettingsPageRequest.setState({ page: "keyboard" });
    await renderSettings();
    expect(
      screen.getByRole("tab", { name: "Keyboard Shortcuts" }),
    ).toHaveAttribute("aria-selected", "true");
    expect(
      await screen.findByRole("heading", { name: "Keyboard Shortcuts" }),
    ).toBeInTheDocument();
    await waitFor(() =>
      expect(useSettingsPageRequest.getState().page).toBeNull(),
    );

    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "tab size" },
    });
    act(() => useSettingsPageRequest.setState({ page: "keyboard" }));
    expect(
      screen.getByRole("tab", { name: "Keyboard Shortcuts" }),
    ).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("searchbox")).toHaveValue("");
    expect(useSettingsPageRequest.getState().page).toBeNull();
  });

  it("selects pages with the up and down arrows", async () => {
    await renderSettings();
    const [appearance, editor, keyboard] = screen.getAllByRole("tab");
    editor.focus();
    fireEvent.keyDown(editor, { key: "ArrowDown" });
    expect(keyboard).toHaveFocus();
    expect(keyboard).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(keyboard, { key: "Home" });
    expect(appearance).toHaveFocus();
    expect(appearance).toHaveAttribute("aria-selected", "true");
  });

  it("lists every shortcut once, Agent and browser ones included", async () => {
    await renderSettings();
    fireEvent.click(screen.getByRole("tab", { name: "Keyboard Shortcuts" }));
    expect(
      (await screen.findByText("Find in chat")).closest("tr"),
    ).toHaveTextContent("Ctrl+F");
    expect(
      (await screen.findByText("New browser tab")).closest("tr"),
    ).toHaveTextContent("Ctrl+T");
    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "find in chat" },
    });
    expect(screen.getByText("Find in chat")).toBeVisible();
    expect(screen.queryByText("New browser tab")).toBeNull();
    expect(useAgentSettingsState.getState().page).toBeNull();
  });

  it("shows the real chord for each shortcut on the Keyboard page", async () => {
    await renderSettings();
    fireEvent.click(screen.getByRole("tab", { name: "Keyboard Shortcuts" }));
    expect(
      screen.getByRole("heading", { name: "Keyboard Shortcuts" }),
    ).toBeInTheDocument();
    const save = (await screen.findByText("Save file")).closest("tr");
    expect(save).not.toBeNull();
    expect(within(save as HTMLElement).getByText("Ctrl+S")).toBeInTheDocument();
    expect(screen.getByText("Go to symbol").closest("tr")).toHaveTextContent(
      "F12",
    );
  });

  it("keeps the Keyboard page read-only", async () => {
    await renderSettings();
    fireEvent.click(screen.getByRole("tab", { name: "Keyboard Shortcuts" }));
    await screen.findByText("Save file");
    expect(screen.queryByRole("switch")).toBeNull();
    expect(screen.queryByRole("combobox")).toBeNull();
  });

  it("marks nav pages that have no match and auto-switches to the first matching page", async () => {
    await renderSettings();
    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "go to symbol" },
    });
    const nav = screen.getByRole("navigation", { name: "Settings pages" });
    expect(within(nav).getByRole("tab", { name: "Editor" })).toHaveAttribute(
      "data-matches",
      "false",
    );
    expect(
      within(nav).getByRole("tab", { name: "Keyboard Shortcuts" }),
    ).toHaveAttribute("data-matches", "true");
    expect(
      within(nav).getByRole("tab", { name: "Keyboard Shortcuts" }),
    ).toHaveAttribute("aria-selected", "true");
    expect(await screen.findByText("Go to symbol")).toBeVisible();
  });

  it("auto-switches from Keyboard to Editor when searching for editor settings", async () => {
    await renderSettings();
    fireEvent.click(screen.getByRole("tab", { name: "Keyboard Shortcuts" }));
    expect(
      screen.getByRole("tab", { name: "Keyboard Shortcuts" }),
    ).toHaveAttribute("aria-selected", "true");

    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "editor.font" },
    });

    expect(screen.getByRole("tab", { name: "Editor" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.queryByText("No matching settings.")).toBeNull();
    expect(await screen.findByLabelText("Font size")).toBeVisible();
    expect(screen.getByLabelText("Font family")).toBeVisible();
  });

  it("filters the Keyboard page rows by the same query", async () => {
    await renderSettings();
    fireEvent.click(screen.getByRole("tab", { name: "Keyboard Shortcuts" }));
    await screen.findByText("Save file");
    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "go to symbol" },
    });
    expect(screen.getByText("Go to symbol")).toBeInTheDocument();
    expect(screen.queryByText("Save file")).toBeNull();
  });

  it("explains, changes, and resets every Editor setting", async () => {
    render(<SettingsSurface />);

    expect(
      await screen.findByRole("heading", { name: "Editor Appearance" }),
    ).toBeInTheDocument();
    expect(screen.getByText("Default: 13px")).toBeInTheDocument();
    expect(screen.getByText("Default: 2 spaces")).toBeInTheDocument();
    expect(screen.getAllByText("Default: On")).toHaveLength(12);
    expect(screen.getAllByText("Default: Off")).toHaveLength(5);
    expect(screen.getByText("Default: Alt")).toBeInTheDocument();
    expect(screen.getByText("Default: Dimmed")).toBeInTheDocument();
    expect(screen.getByText("Default: System mono")).toBeInTheDocument();
    expect(screen.getByText("Default: 1.65")).toBeInTheDocument();
    expect(screen.getByText("Default: 12px")).toBeInTheDocument();
    const files = screen.getByRole("group", { name: "Files" });
    const search = screen.getByRole("group", { name: "Search" });
    const terminal = screen.getByRole("group", { name: "Terminal" });
    expect(within(search).getByLabelText("Use ignore files")).toBeChecked();
    expect(
      within(terminal).getByLabelText("Terminal font size"),
    ).toBeInTheDocument();
    const git = screen.getByRole("group", { name: "Git" });
    expect(within(git).getByLabelText("Auto refresh")).toBeChecked();
    expect(within(git).getByLabelText("Decorations")).toBeChecked();
    expect(within(git).getByLabelText("Change markers")).toBeChecked();
    const ignored = within(files).getByLabelText("Ignored files in Explorer");
    expect(
      within(ignored)
        .getAllByRole("option")
        .map((option) => option.textContent),
    ).toEqual(["Dimmed", "Hidden"]);
    expect(screen.getByRole("searchbox")).toHaveClass("input");
    const display = screen.getByRole("group", { name: "Text" });
    const indentation = screen.getByRole("group", { name: "Editing" });
    expect(within(display).getByLabelText("Font size")).toBeInTheDocument();
    expect(within(display).getByLabelText("Line numbers")).toBeChecked();
    expect(within(display).getByLabelText("Word wrap")).not.toBeChecked();
    expect(within(display).getByLabelText("Show whitespace")).not.toBeChecked();
    expect(within(indentation).getByLabelText("Tab size")).toBeInTheDocument();
    expect(within(display).getByLabelText("Match brackets")).toBeChecked();
    expect(within(display).getByLabelText("Code folding")).toBeChecked();
    expect(
      within(display).getByLabelText("Highlight occurrences"),
    ).toBeChecked();
    expect(
      within(indentation).getByLabelText("Auto-close brackets"),
    ).toBeChecked();
    const modifier = within(indentation).getByLabelText(
      "Multi-cursor modifier",
    );
    expect(modifier).toHaveClass("select");
    expect(
      within(modifier)
        .getAllByRole("option")
        .map((option) => option.textContent),
    ).toEqual(["Alt", "Ctrl"]);
    expect(screen.getByLabelText("Font size")).toHaveClass("select");
    expect(screen.getByLabelText("Tab size")).toHaveClass("select");
    expect(screen.getByLabelText("Font size")).toHaveAccessibleDescription(
      "Controls the text size inside code files and diff viewers. Default: 13px",
    );
    expect(
      screen.getByLabelText("Show whitespace"),
    ).toHaveAccessibleDescription(
      "Reveals spaces and tabs when indentation is unclear. Default: Off",
    );
    const reset = screen.getByRole("button", {
      name: "Reset Editor Appearance",
    });
    expect(reset).toHaveClass("button", "button--compact");
    expect(reset).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Font size"), {
      target: { value: "16" },
    });
    fireEvent.change(screen.getByLabelText("Tab size"), {
      target: { value: "4" },
    });
    fireEvent.click(screen.getByLabelText("Word wrap"));
    fireEvent.click(screen.getByLabelText("Line numbers"));
    fireEvent.click(screen.getByLabelText("Show whitespace"));
    fireEvent.click(screen.getByLabelText("Code folding"));
    fireEvent.change(modifier, { target: { value: "ctrlCmd" } });
    fireEvent.click(within(search).getByLabelText("Use ignore files"));
    fireEvent.change(ignored, { target: { value: "hidden" } });
    fireEvent.change(within(display).getByLabelText("Font family"), {
      target: { value: "jetbrainsMono" },
    });
    fireEvent.change(within(display).getByLabelText("Line height"), {
      target: { value: "1.5" },
    });
    fireEvent.click(within(display).getByLabelText("Highlight active line"));
    fireEvent.click(within(display).getByLabelText("Indent guides"));
    fireEvent.click(within(indentation).getByLabelText("Insert spaces"));
    fireEvent.click(within(files).getByLabelText("Trim trailing whitespace"));
    fireEvent.click(within(files).getByLabelText("Insert final newline"));
    fireEvent.change(within(files).getByLabelText("Auto save"), {
      target: { value: "afterDelay" },
    });
    fireEvent.change(within(terminal).getByLabelText("Terminal font size"), {
      target: { value: "14" },
    });
    expect(useEditorSettingsStore.getState().settings).toEqual({
      ...DEFAULT_EDITOR_SETTINGS,
      "search.useIgnoreFiles": false,
      "explorer.showIgnored": "hidden",
      "editor.folding": false,
      "editor.multiCursorModifier": "ctrlCmd",
      "editor.fontSize": 16,
      "editor.fontFamily": "jetbrainsMono",
      "editor.lineHeight": "1.5",
      "editor.highlightActiveLine": false,
      "editor.indentGuides": false,
      "editor.tabSize": 4,
      "editor.insertSpaces": false,
      "editor.wordWrap": true,
      "editor.lineNumbers": false,
      "editor.renderWhitespace": true,
      "files.trimTrailingWhitespace": true,
      "files.insertFinalNewline": true,
      "files.autoSave": "afterDelay",
      "terminal.fontSize": 14,
    });
    expect(reset).toBeEnabled();
    fireEvent.click(reset);
    expect(useEditorSettingsStore.getState().settings).toEqual(
      DEFAULT_EDITOR_SETTINGS,
    );
    expect(reset).toBeDisabled();

    await waitFor(() =>
      expect(useEditorSettingsStore.getState().persistencePhase).toBe("idle"),
    );
  });

  it("edits the files.exclude pattern list and refuses patterns the store would refuse", async () => {
    render(<SettingsSurface />);
    const files = await screen.findByRole("group", { name: "Files" });
    const list = within(files).getByRole("list", { name: "Exclude" });
    expect(
      within(list)
        .getAllByRole("listitem")
        .map((item) => item.textContent),
    ).toEqual([
      "**/.git",
      "**/.svn",
      "**/.hg",
      "**/CVS",
      "**/.DS_Store",
      "**/Thumbs.db",
    ]);
    const input = within(files).getByLabelText("Add to Exclude");
    const add = within(files).getByRole("button", { name: "Add Pattern" });

    fireEvent.change(input, { target: { value: "  **/dist  " } });
    fireEvent.click(add);
    expect(useEditorSettingsStore.getState().settings["files.exclude"]).toEqual(
      [
        "**/.git",
        "**/.svn",
        "**/.hg",
        "**/CVS",
        "**/.DS_Store",
        "**/Thumbs.db",
        "**/dist",
      ],
    );
    expect(input).toHaveValue("");

    for (const [pattern, message] of [
      ["**/dist", "That pattern is already listed."],
      ["/dist", "Write the pattern relative to the project"],
      ["", "Enter a pattern."],
    ] as const) {
      fireEvent.change(input, { target: { value: pattern } });
      fireEvent.submit(input);
      expect(input).toHaveAccessibleDescription(
        expect.stringContaining(message),
      );
      expect(input).toHaveAttribute("aria-invalid", "true");
    }
    expect(
      useEditorSettingsStore.getState().settings["files.exclude"],
    ).toHaveLength(7);

    fireEvent.click(
      within(files).getByRole("button", { name: "Remove **/.git" }),
    );
    expect(
      within(files).getByRole("button", { name: "Remove **/.svn" }),
    ).toHaveFocus();
    expect(
      useEditorSettingsStore.getState().settings["files.exclude"],
    ).not.toContain("**/.git");
    const reset = screen.getByRole("button", {
      name: "Reset Editor Appearance",
    });
    expect(reset).toBeEnabled();
    fireEvent.click(reset);
    expect(useEditorSettingsStore.getState().settings["files.exclude"]).toEqual(
      DEFAULT_EDITOR_SETTINGS["files.exclude"],
    );
    expect(reset).toBeDisabled();
    await waitFor(() =>
      expect(useEditorSettingsStore.getState().persistencePhase).toBe("idle"),
    );
  });

  it("stops adding patterns at the list's cap", async () => {
    useEditorSettingsStore.setState({
      settings: {
        ...useEditorSettingsStore.getState().settings,
        "files.exclude": Array.from({ length: 50 }, (_, index) => `p${index}`),
      },
    });
    render(<SettingsSurface />);
    const files = await screen.findByRole("group", { name: "Files" });
    expect(within(files).getByLabelText("Add to Exclude")).toHaveAttribute(
      "readonly",
    );
    expect(
      within(files).getByRole("button", { name: "Add Pattern" }),
    ).toBeDisabled();
    expect(
      within(files).getByText("The list holds at most 50 patterns."),
    ).toBeInTheDocument();
  });

  it("keeps settings read-only until the durable record has loaded", async () => {
    useEditorSettingsStore.setState({
      persistenceReady: false,
      persistencePhase: "loading",
    });
    render(<SettingsSurface />);

    expect(screen.getByRole("region", { name: "Settings" })).toHaveAttribute(
      "aria-busy",
      "true",
    );
    expect(screen.getByRole("status")).toHaveTextContent(
      "Loading editor settings…",
    );
    expect(await screen.findByLabelText("Font size")).toBeDisabled();
    expect(screen.getByLabelText("Line numbers")).toBeDisabled();
    expect(screen.getByLabelText("Word wrap")).toBeDisabled();
    expect(screen.getByLabelText("Show whitespace")).toBeDisabled();
    expect(screen.getByLabelText("Tab size")).toBeDisabled();
    expect(
      screen.getByRole("button", { name: "Reset Editor Appearance" }),
    ).toBeDisabled();
  });

  it("filters individual rows while preserving the matching group", async () => {
    render(<SettingsSurface />);
    await screen.findByLabelText("Show whitespace");

    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "whitespace" },
    });
    expect(screen.getByRole("group", { name: "Text" })).toBeInTheDocument();
    expect(screen.getByLabelText("Show whitespace")).toBeInTheDocument();
    expect(screen.queryByLabelText("Font size")).toBeNull();
    expect(screen.queryByRole("group", { name: "Editing" })).toBeNull();

    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "numbered" },
    });
    expect(screen.getByLabelText("Line numbers")).toBeInTheDocument();
    expect(screen.queryByLabelText("Show whitespace")).toBeNull();

    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "unclear" },
    });
    expect(screen.getByLabelText("Show whitespace")).toBeInTheDocument();
    expect(screen.queryByLabelText("Line numbers")).toBeNull();

    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "tab size" },
    });
    expect(screen.getByRole("group", { name: "Editing" })).toBeInTheDocument();
    expect(screen.getByLabelText("Tab size")).toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Text" })).toBeNull();

    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "reset" },
    });
    expect(
      screen.getByRole("button", { name: "Reset Editor Appearance" }),
    ).toBeInTheDocument();
    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "nonexistent-setting-xyz" },
    });
    expect(screen.getByRole("status")).toHaveTextContent(
      "No matching settings.",
    );
  });

  it("shows persistence failure without private details and exposes Retry", () => {
    const retryPersistence = vi.fn();
    useEditorSettingsStore.setState({
      persistencePhase: "error",
      persistenceErrorKind: "save",
      persistenceMessage: "Editor settings could not be saved.",
      retryPersistence,
    });

    render(<SettingsSurface />);

    expect(getWarning()).toHaveTextContent(
      "Editor settings could not be saved.",
    );
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(retryPersistence).toHaveBeenCalledOnce();
  });

  it("freezes Retry while the workbench is closing", () => {
    useEditorSettingsStore.setState({
      persistenceClosing: true,
      persistencePhase: "error",
      persistenceErrorKind: "save",
      persistenceMessage: "Editor settings could not be saved.",
    });

    render(<SettingsSurface />);

    expect(getWarning()).toHaveTextContent(
      "Editor settings could not be saved.",
    );
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("matches settings by their canonical setting ID such as editor.wordWrap", async () => {
    render(<SettingsSurface />);
    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: "editor.wordWrap" },
    });
    expect(await screen.findByLabelText("Word wrap")).toBeInTheDocument();
  });
});
