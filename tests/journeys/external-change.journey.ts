import { existsSync, rmSync, writeFileSync } from "node:fs";
import { readWorkspaceFile, workspaceFile } from "./support/backend";
import { expect, switchMode, test, type Page } from "./support/fixtures";

// #235: another program changes a File that has unsaved edits in Sage. The
// native file watch notices; the banner lets the user keep theirs or reload.
async function openExample(page: Page) {
  await switchMode(page, "Editor");
  const tree = page.getByRole("tree", { name: "Project files" });
  await tree.getByRole("treeitem", { name: "Toggle folder src" }).click();
  await tree
    .getByRole("treeitem", { name: "Open file src/example.ts" })
    .click();
  const editor = page.locator(".cm-content");
  await expect(editor).toContainText("export const example = 1;");
  await editor.click();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type("// mine");
  return editor;
}

test("Keep mine writes the buffer over a change made on disk", async ({
  sage: page,
}) => {
  const editor = await openExample(page);
  writeFileSync(workspaceFile("src/example.ts"), "// written elsewhere\n");
  const banner = page.getByRole("group", { name: "External change" });
  await expect(banner).toBeVisible();
  await banner.getByRole("button", { name: "Keep mine" }).click();
  await expect(banner).toHaveCount(0);
  // Back in the editor, so the save is one keystroke away.
  await expect(editor).toBeFocused();
  await page.keyboard.press("ControlOrMeta+s");
  await expect
    .poll(() => readWorkspaceFile("src/example.ts"))
    .toBe("export const example = 1;\n// mine");
  await expect(editor).toContainText("// mine");
});

test("Reload replaces unsaved edits with the File on disk", async ({
  sage: page,
}) => {
  const editor = await openExample(page);
  writeFileSync(workspaceFile("src/example.ts"), "// written elsewhere\n");
  const banner = page.getByRole("group", { name: "External change" });
  await banner.getByRole("button", { name: "Reload" }).click();
  await expect(banner).toHaveCount(0);
  await expect(editor).toContainText("// written elsewhere");
  await expect(editor).not.toContainText("// mine");
  expect(readWorkspaceFile("src/example.ts")).toBe("// written elsewhere\n");
});

test("Keep mine brings back a File deleted on disk when saved", async ({
  sage: page,
}) => {
  const editor = await openExample(page);
  rmSync(workspaceFile("src/example.ts"));
  const banner = page.getByRole("group", { name: "Deleted file" });
  await expect(banner).toBeVisible();
  await expect(banner.getByRole("button", { name: "Reload" })).toHaveCount(0);
  await banner.getByRole("button", { name: "Keep mine" }).click();
  const pending = page.getByRole("group", { name: "Kept version" });
  await expect(pending).toContainText("saving creates it again");
  await expect(editor).toBeFocused();
  await page.keyboard.press("ControlOrMeta+s");
  await expect(pending).toHaveCount(0);
  await expect
    .poll(() => existsSync(workspaceFile("src/example.ts")))
    .toBe(true);
  expect(readWorkspaceFile("src/example.ts")).toBe(
    "export const example = 1;\n// mine",
  );
});
