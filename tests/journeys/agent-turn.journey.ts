import {
  addFakeAgent,
  expect,
  openSage,
  startChat,
  test,
} from "./support/fixtures";

// AC-01: a turn from the composer to a completed answer, against the real
// backend and an ACP agent process replaying a recorded session.
test("a turn runs to completion and the chat outlives a reload", async ({
  sage: page,
}) => {
  await addFakeAgent(page, "custom-acp-plain");
  await startChat(page, "Say hello");

  const chat = page.getByRole("region", { name: "Agent chat Chat: Say hello" });
  const turn = chat.getByRole("region", { name: "Turn 0" });
  const answer = "Synthetic replay: a plain turn from your own ACP agent.";
  await expect(turn.getByText("Say hello", { exact: true })).toBeVisible();
  await expect(turn.getByText(answer)).toBeVisible();
  await expect(chat.getByRole("status", { name: "Completed" })).toBeVisible();
  await expect(
    page.getByRole("status", { name: "Chat status: Done" }),
  ).toBeVisible();
  const projects = page.getByRole("complementary", {
    name: "Projects and chats",
  });
  await expect(
    projects.getByRole("button", { name: "Open chat Say hello" }),
  ).toBeVisible();
  await expect(
    page.getByRole("region", { name: "Agent chat" }).getByRole("combobox", {
      name: "Message agent",
    }),
  ).toBeEditable();

  // The transcript is durable: a reload shows the same chat and answer.
  await page.reload();
  await openSage(page);
  await projects.getByRole("button", { name: "Open chat Say hello" }).click();
  await expect(turn.getByText(answer)).toBeVisible();
});

test("Cancel ends a running turn and keeps what streamed", async ({
  sage: page,
}) => {
  await addFakeAgent(page, "claude-turn-stopped");
  await startChat(page, "Start something long");

  const chat = page.getByRole("region", {
    name: "Agent chat Chat: Start something long",
  });
  const turn = chat.getByRole("region", { name: "Turn 0" });
  const streamed = turn.getByText(
    "The synthetic example is available for native replay",
  );
  await expect(streamed).toBeVisible();
  const cancel = page.getByRole("button", { name: "Cancel turn" });
  await cancel.click();
  await expect(
    turn.getByRole("status", { name: "Cancelled by you" }),
  ).toBeVisible();
  await expect(streamed).toBeVisible();
  await expect(cancel).toHaveCount(0);
  await expect(
    page.getByRole("region", { name: "Agent chat" }).getByRole("combobox", {
      name: "Message agent",
    }),
  ).toBeEditable();
});
