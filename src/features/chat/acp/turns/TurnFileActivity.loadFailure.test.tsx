import { act, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { snapshotPage } from "../../../../app/chat/agentDiff.fixture";
import { NavigationPart } from "../../lazy/navigationPart";
import { TurnFileActivity } from "./TurnFileActivity";

vi.mock("../../transcript/ChatNavigation", () => {
  throw new Error("Navigation could not load");
});

it("keeps the incomplete-workspace warning visible if navigation cannot load", async () => {
  const page = snapshotPage();
  page.turns[0].items = [];
  render(
    <TurnFileActivity page={page} turn={page.turns[0]} workspaceIncomplete />,
  );
  await act(async () => {
    await expect(NavigationPart.preload()).rejects.toMatchObject({
      cause: { message: "Navigation could not load" },
    });
  });
  expect(screen.getByRole("status")).toHaveTextContent(
    "Workspace tracking is incomplete.",
  );
  expect(screen.queryByRole("region", { name: "Edited files" })).toBeNull();
});
