import { addFakeAgent, expect, startChat, test } from "./support/fixtures";

const ANSWER = "Synthetic replay: a plain turn from your own ACP agent.";

// The backend stops without warning (a crash, or a Rust rebuild under
// `npm run dev`). The tab waits for the next run and reloads by itself, and
// the chat comes back from the durable store.
test("the tab reconnects after the backend restarts and keeps the chat", async ({
  sage: page,
  backend,
}) => {
  await addFakeAgent(page, "custom-acp-plain");
  await startChat(page, "Before the crash");
  await expect(page.getByText(ANSWER)).toBeVisible();

  await backend.stop();
  await expect(
    page
      .getByRole("status")
      .filter({ hasText: "Reconnecting to the Sage backend" }),
  ).toBeVisible();
  await backend.start({ resume: true });
  await expect(page.locator("main.workbench")).toBeVisible({ timeout: 60_000 });
  await page
    .getByRole("complementary", { name: "Projects and chats" })
    .getByRole("button", { name: "Open chat Before the crash" })
    .click();
  await expect(page.getByText(ANSWER)).toBeVisible();
});

// Home leaves a chat for a fresh draft; the chat stays one click away.
test("Home opens a new draft and the chat is still there", async ({
  sage: page,
}) => {
  await addFakeAgent(page, "custom-acp-plain");
  await startChat(page, "Keep me");
  await expect(page.getByText(ANSWER)).toBeVisible();

  await page.getByRole("button", { name: "Home" }).click();
  const draft = page.getByRole("region", { name: "New chat draft" });
  await expect(draft).toBeVisible();
  await expect(
    draft.getByRole("combobox", { name: "Message agent" }),
  ).toBeFocused();
  await expect(page.getByText(ANSWER)).toHaveCount(0);

  await page
    .getByRole("complementary", { name: "Projects and chats" })
    .getByRole("button", { name: "Open chat Keep me" })
    .click();
  await expect(page.getByText(ANSWER)).toBeVisible();
});
