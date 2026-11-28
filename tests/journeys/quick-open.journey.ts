import { expect, switchMode, test } from "./support/fixtures";

// EP-08: Quick Open searches the project's real file index and opens a File.
test("Quick Open finds a File by name and opens it", async ({ sage: page }) => {
  await switchMode(page, "Editor");
  await page.keyboard.press("ControlOrMeta+p");
  const dialog = page.getByRole("dialog", { name: "Quick Open" });
  const box = dialog.getByRole("combobox");
  await expect(box).toBeFocused();
  await box.fill("sum");
  const option = dialog.getByRole("option", { name: /sum\.ts/u });
  await expect(option).toHaveCount(1);
  await box.press("Enter");
  await expect(dialog).toHaveCount(0);
  await expect(
    page.getByRole("tablist", { name: "Tabs" }).getByRole("tab", {
      name: /sum\.ts/u,
    }),
  ).toBeVisible();
  await expect(page.locator(".cm-content")).toContainText(
    "export function sum(values: number[])",
  );
});
