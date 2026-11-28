import { paths } from "./support/backend";
import { expect, openSage, test } from "./support/fixtures";

// Settings: a user adds their own ACP agent, the composer offers it, and
// removing it takes it away again. Saved by the real settings store.
test("an ACP agent added in Settings appears in the composer until removed", async ({
  sage: page,
}) => {
  const settings = page.getByRole("dialog", { name: "Agent settings" });
  const openHarnessSettings = async () => {
    await page.getByRole("button", { name: "Open settings" }).first().click();
    await settings.getByRole("button", { name: "Harnesses" }).click();
  };
  await openHarnessSettings();
  const agents = page.getByRole("region", { name: "Your ACP agents" });
  await agents.getByRole("button", { name: "Add ACP agent" }).click();
  await agents.getByLabel("Name", { exact: true }).fill("My agent");
  await agents.getByLabel("Executable path").fill(paths.fakeAgent);
  await agents
    .getByLabel("Arguments (one per line)")
    .fill("--case\ncustom-acp-plain\n--seed\n0");
  await agents.getByRole("button", { name: "Save agent" }).click();
  await expect(agents.getByText("My agent", { exact: true })).toBeVisible();
  await settings.getByRole("button", { name: "Close settings" }).click();

  await page.getByRole("button", { name: "New chat", exact: true }).click();
  const draft = page.getByRole("region", { name: "New chat draft" });
  await draft.getByRole("button", { name: "Harness" }).click();
  const harnesses = page.getByRole("dialog", { name: "Harness" });
  await expect(
    harnesses.getByRole("option", { name: /^My agent — available/u }),
  ).toBeVisible();
  await page.keyboard.press("Escape");

  await openHarnessSettings();
  await agents.getByRole("button", { name: "Remove" }).click();
  await expect(agents.getByText("My agent", { exact: true })).toHaveCount(0);
  // The removal is saved: a fresh load no longer offers the agent.
  await page.reload();
  await openSage(page);
  await page.getByRole("button", { name: "New chat", exact: true }).click();
  await draft.getByRole("button", { name: "Harness" }).click();
  await expect(
    harnesses.getByRole("option", { name: /^Codex/u }),
  ).toBeVisible();
  await expect(
    harnesses.getByRole("option", { name: /^My agent/u }),
  ).toHaveCount(0);
});
