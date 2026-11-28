import { existsSync, statSync } from "node:fs";
import { workspaceFile } from "./support/backend";
import { addFakeAgent, expect, startChat, test } from "./support/fixtures";

// The terminal dock runs a real shell in the project folder. `mkdir` means
// the same in cmd, PowerShell and POSIX shells.
test("the terminal runs a command in the project folder", async ({
  sage: page,
}) => {
  // The terminal belongs to a chat and opens in its folder.
  await addFakeAgent(page, "custom-acp-plain");
  await startChat(page, "Open a terminal");
  await expect(
    page.getByText("Synthetic replay: a plain turn from your own ACP agent."),
  ).toBeVisible();
  await page.getByRole("button", { name: "Toggle terminal" }).click();
  const terminal = page.locator(".xterm");
  await expect(terminal).toBeVisible();
  await terminal.click();
  await page.keyboard.type("mkdir made-in-terminal");
  await page.keyboard.press("Enter");
  const made = workspaceFile("made-in-terminal");
  await expect.poll(() => existsSync(made)).toBe(true);
  expect(statSync(made).isDirectory()).toBe(true);
});
