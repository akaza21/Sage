import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { composerAvailability } from "./ComposerAvailabilityNotice";
import { ComposerNoticeFrame } from "./ComposerStatusNotices";

afterEach(cleanup);

function renderAvailability(reason: string | null, compact = false) {
  const [described, notices] = composerAvailability({
    reason,
    id: "composer-disabled-reason",
    scope: "chat-a",
    compact,
  });
  return render(
    <div>
      {described}
      <ComposerNoticeFrame {...notices} />
    </div>,
  );
}

describe("composerAvailability", () => {
  it.each([
    "Wait for the current action to finish.",
    "Wait for the project to finish loading.",
    "Wait for the active turn to finish.",
    "Wait while Sage checks the selected harness.",
    "Saving queued message.",
    "Loading chat history.",
  ])(
    "keeps transient wait state %s sr-only instead of rendering a composer banner",
    (reason) => {
      const { container } = renderAvailability(reason);
      const description = screen.getByText(reason);
      expect(description).toHaveAttribute("id", "composer-disabled-reason");
      expect(description).toHaveClass("sr-only");
      expect(container.querySelector(".composer__notices")).toBeNull();
      expect(container.querySelector(".composer__disabled-reason")).toBeNull();
    },
  );

  it("keeps genuine blocking reasons visible inside the composer notice stack", () => {
    const { container } = renderAvailability("Codex is unavailable.");
    const reason = screen.getByText("Codex is unavailable.");
    expect(reason).toHaveClass("composer__disabled-reason");
    expect(reason).not.toHaveClass("sr-only");
    expect(container.querySelector(".composer__notices")).toContainElement(
      reason,
    );
  });
});
