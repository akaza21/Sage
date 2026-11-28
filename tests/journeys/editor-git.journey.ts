import { existsSync } from "node:fs";
import { git, readWorkspaceFile, workspaceFile } from "./support/backend";
import { expect, switchMode, test } from "./support/fixtures";

// The Editor end to end: Explorer opens a File from disk, an edit saves back
// to disk, and Source Control shows and commits the change with git.
test("an edit opened from Explorer saves to disk and commits with git", async ({
  sage: page,
}) => {
  await switchMode(page, "Editor");
  const tree = page.getByRole("tree", { name: "Project files" });
  await tree.getByRole("treeitem", { name: "Toggle folder src" }).click();
  await tree
    .getByRole("treeitem", { name: "Open file src/example.ts" })
    .click();
  await expect(
    page.getByRole("tablist", { name: "Tabs" }).getByRole("tab", {
      name: /example\.ts/u,
    }),
  ).toBeVisible();
  const editor = page.locator(".cm-content");
  await expect(editor).toContainText("export const example = 1;");

  await editor.click();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type("export const saved = true;");
  await page.keyboard.press("ControlOrMeta+s");
  await expect
    .poll(() => readWorkspaceFile("src/example.ts"))
    .toBe("export const example = 1;\nexport const saved = true;");

  await page
    .getByRole("navigation", { name: "Activity" })
    .getByRole("button", { name: "Source Control" })
    .click();
  // A changed File opens as its own Diff tab against the last commit.
  await page
    .getByRole("button", { name: "Open diff for src/example.ts" })
    .click();
  await expect(page.locator(".diff-line--added").first()).toContainText(
    "export const saved = true;",
  );
  // Opening the Diff moved the tool rail to Explorer, which follows it.
  await page
    .getByRole("navigation", { name: "Activity" })
    .getByRole("button", { name: "Source Control" })
    .click();
  await page
    .getByRole("button", { name: "Stage src/example.ts in workspace" })
    .click();
  await expect
    .poll(() => git("diff", "--cached", "--name-only"))
    .toBe("src/example.ts");
  await page
    .getByRole("textbox", { name: /^Commit message for/u })
    .fill("Save from Sage");
  await page
    .getByRole("button", { name: /^Commit staged changes in/u })
    .click();
  await expect
    .poll(() => git("log", "-1", "--format=%s"))
    .toBe("Save from Sage");
  expect(git("status", "--porcelain")).toBe("");
  await expect(
    page.getByRole("button", { name: "Open diff for src/example.ts" }),
  ).toHaveCount(0);
});

// ED-16: Explorer renames a File on disk from its context menu.
test("Explorer renames a File on disk", async ({ sage: page }) => {
  await switchMode(page, "Editor");
  // TODO(owner bug): rename at startup. Rename refuses with "Select one
  // visible regular file..." while the repository's first status read runs.
  // Remove this wait once that is fixed.
  await expect(
    page.getByRole("button", { name: "Switch branch in workspace" }),
  ).toContainText("main");
  const tree = page.getByRole("tree", { name: "Project files" });
  await tree
    .getByRole("treeitem", { name: "Open file README.md" })
    .click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Rename/u }).click();
  const dialog = page.getByRole("dialog", { name: "Rename File" });
  await dialog.getByLabel("File name").fill("GUIDE.md");
  await dialog.getByRole("button", { name: "Rename" }).click();
  await expect(dialog).toHaveCount(0);

  await expect.poll(() => existsSync(workspaceFile("GUIDE.md"))).toBe(true);
  expect(existsSync(workspaceFile("README.md"))).toBe(false);
  expect(readWorkspaceFile("GUIDE.md")).toBe(
    "# Journey workspace\n\nA project for Sage's journeys.\n",
  );
  await expect(
    tree.getByRole("treeitem", { name: "Open file GUIDE.md" }),
  ).toBeVisible();
  await expect(
    tree.getByRole("treeitem", { name: "Open file README.md" }),
  ).toHaveCount(0);
});
