import { addFakeAgent, expect, startChat, test } from "./support/fixtures";

// An agent asks before running a tool; the user allows it and the turn
// finishes with the tool's result.
test("a tool waits for approval and runs once allowed", async ({
  sage: page,
}) => {
  await addFakeAgent(page, "claude-approval-approved");
  await startChat(page, "Set up the approval");
  const chat = page.getByRole("region", {
    name: "Agent chat Chat: Set up the approval",
  });
  await expect(
    chat.getByText("Synthetic approval setup completed. No tool was run."),
  ).toBeVisible();

  const composer = page
    .getByRole("region", { name: "Agent chat" })
    .getByRole("combobox", { name: "Message agent" });
  await composer.fill("Inspect the example");
  await composer.press("Enter");
  const request = page.getByRole("group", { name: "Permission request" });
  await expect(
    request.getByText("Allow this command?", { exact: true }),
  ).toBeVisible();
  await expect(
    request.getByText("printf '%s\\n' 'Inspect synthetic example 1'"),
  ).toBeVisible();
  await expect(
    page.getByRole("status", { name: "Chat status: Awaiting approval" }),
  ).toBeVisible();
  await request.getByRole("button", { name: /^Allow once/u }).click();
  await expect(request).toHaveCount(0);
  await expect(
    page.getByRole("status", { name: "Chat status: Done" }),
  ).toBeVisible();
  // The finished tool folds into the turn's work summary.
  const turn = chat.getByRole("region", { name: "Turn 1" });
  await turn.getByRole("button", { name: /^Worked for/u }).click();
  await expect(
    turn.getByText("Ran printf '%s\\n' 'Inspect synthetic example 1'"),
  ).toBeVisible();
});

// Ask mode: an agent that edits a File without asking first is stopped,
// and the chat says why.
test("an edit made without approval in Ask mode stops the turn", async ({
  sage: page,
}) => {
  await addFakeAgent(page, "claude-file-diff-tab");
  await startChat(page, "Bump the example");
  const turn = page
    .getByRole("region", { name: "Agent chat Chat: Bump the example" })
    .getByRole("region", { name: "Turn 0" });
  const failure = turn.getByRole("group", { name: "Turn failed" });
  await expect(failure).toContainText(
    "The agent completed a non-read tool without Sage approval in Ask mode.",
  );
  await expect(
    page.getByRole("region", { name: "Agent chat" }).getByRole("combobox", {
      name: "Message agent",
    }),
  ).toBeEditable();
});

// Commands the agent reports appear in the composer's / menu, and a chosen
// command goes to the agent with its input.
test("the / menu offers the agent's commands and sends the chosen one", async ({
  sage: page,
}) => {
  await addFakeAgent(page, "custom-acp-commands");
  await startChat(page, "First message");
  const chat = page.getByRole("region", {
    name: "Agent chat Chat: First message",
  });
  // The replay agent answers with the prompt it received.
  await expect(
    chat.getByRole("region", { name: "Turn 0" }).getByRole("code"),
  ).toHaveText("First message");

  const composer = page
    .getByRole("region", { name: "Agent chat" })
    .getByRole("combobox", { name: "Message agent" });
  await composer.fill("/");
  const menu = page.getByRole("listbox");
  await expect(menu.getByRole("option", { name: /review/u })).toBeVisible();
  await expect(menu.getByRole("option", { name: /lint/u })).toBeVisible();
  await expect(
    menu.getByRole("option", { name: /search-issues/u }),
  ).toBeVisible();
  await composer.pressSequentially("rev");
  await expect(menu.getByRole("option")).toHaveCount(1);
  await composer.press("Enter");
  await expect(composer).toHaveValue(/^\/review /u);
  await composer.pressSequentially("the tests");
  await composer.press("Enter");
  const turn = chat.getByRole("region", { name: "Turn 1" });
  await expect(turn.getByText("/review", { exact: true })).toBeVisible();
  await expect(turn.getByRole("code")).toHaveText("/review the tests");
});
