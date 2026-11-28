import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { DeferredTurnFileActivity } from "./DeferredChatDetails";
import { snapshotPage } from "../../../app/agentDiff.fixture";

afterEach(cleanup);

it("shows the edit card only while a turn reports edits", async () => {
  const page = snapshotPage();
  const { rerender } = render(
    <DeferredTurnFileActivity
      page={page}
      turn={{ ...page.turns[0], items: [] }}
    />,
  );
  expect(screen.queryByRole("region", { name: "Edited files" })).toBeNull();
  rerender(<DeferredTurnFileActivity page={page} turn={page.turns[0]} />);
  expect(
    await screen.findByRole("region", { name: "Edited files" }),
  ).toBeVisible();
  rerender(
    <DeferredTurnFileActivity
      page={page}
      turn={{ ...page.turns[0], items: [] }}
    />,
  );
  expect(screen.queryByRole("region", { name: "Edited files" })).toBeNull();
});
