import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  notePlace,
  recentEditorFiles,
  resetEditorHistory,
} from "../../app/editorHistory";
import { ChatHome } from "./ChatHome";

afterEach(() => {
  cleanup();
  resetEditorHistory();
});

describe("ChatHome (Phase 6 F16)", () => {
  it("renders context pill, 3 non-auto-sending starters, and dynamic kbd hints", async () => {
    const onSelectStarter = vi.fn();
    render(
      <ChatHome
        projectName="Sage"
        harnessName="Claude Code"
        modelId="claude-opus-4-5-20251101"
        onSelectStarter={onSelectStarter}
      />,
    );
    expect(screen.getByText("What should we work on?")).toBeVisible();
    expect(
      await screen.findByText("Claude Code · Claude Opus 4.5"),
    ).toBeVisible();
    const starters = screen.getByRole("group", { name: "Starter prompts" });
    const buttons = starters.querySelectorAll("button");
    expect(buttons).toHaveLength(3);
    fireEvent.click(
      screen.getByRole("button", { name: "Explain this codebase" }),
    );
    expect(onSelectStarter).toHaveBeenCalledWith("Explain this codebase");
    expect(screen.getByText(/Switch to Editor/)).toBeVisible();
    expect(screen.getByText(/Command Palette/)).toBeVisible();
  });
});

describe("recentEditorFiles (Phase 6 F16)", () => {
  it("returns up to 5 distinct recent files for the matching project", () => {
    for (let i = 1; i <= 7; i++) {
      notePlace({
        projectId: "p1",
        resource: { rootId: "r1", relativePath: `src/file${i}.ts` },
        line: 1,
        column: 1,
      });
    }
    const recent = recentEditorFiles("p1", 5);
    expect(recent.map((r) => r.relativePath)).toEqual([
      "src/file7.ts",
      "src/file6.ts",
      "src/file5.ts",
      "src/file4.ts",
      "src/file3.ts",
    ]);
    expect(recentEditorFiles("other", 5)).toEqual([]);
  });
});
