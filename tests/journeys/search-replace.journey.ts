import { readWorkspaceFile } from "./support/backend";
import { expect, switchMode, test } from "./support/fixtures";

const COUNTING = {
  "src/a.ts": "const total = count(items);\nconst label = count(names);\n",
  "src/b.ts": "export const rows = count(rows);\n",
  "src/untouched.ts": "export const kept = 1;\n",
};

test.use({ workspaceFiles: COUNTING });

// Workspace Search finds matches across the project's files; Replace all
// previews the changes and writes them to disk.
test("Search finds matches and Replace all rewrites them on disk", async ({
  sage: page,
}) => {
  await switchMode(page, "Editor");
  await page
    .getByRole("navigation", { name: "Activity" })
    .getByRole("button", { name: "Search" })
    .click();
  await page.getByRole("searchbox", { name: "Search text" }).fill("count(");
  await page.keyboard.press("Enter");
  await expect(
    page.getByRole("button", { name: /^Open src\/a\.ts at line 2,/u }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: /^Open src\/b\.ts at line 1,/u }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: /untouched\.ts/u }),
  ).toHaveCount(0);

  await page.getByRole("button", { name: "Toggle Replace" }).click();
  await page.getByLabel("Replace text").fill("tally(");
  await page.getByRole("button", { name: "Replace all", exact: true }).click();
  const changes = page.getByRole("list", { name: "Changes to make" });
  await expect(
    changes.getByRole("listitem", { name: "src/a.ts: 2 matches" }),
  ).toBeVisible();
  await expect(
    changes.getByRole("listitem", { name: "src/b.ts: 1 match" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Replace", exact: true }).click();

  await expect
    .poll(() => readWorkspaceFile("src/a.ts"))
    .toBe("const total = tally(items);\nconst label = tally(names);\n");
  expect(readWorkspaceFile("src/b.ts")).toBe(
    "export const rows = tally(rows);\n",
  );
  expect(readWorkspaceFile("src/untouched.ts")).toBe(
    "export const kept = 1;\n",
  );
});
