import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { UserPromptClamp } from "./UserPromptClamp";

afterEach(cleanup);

it("clamps a prompt until Expand releases it", () => {
  const { container } = render(
    <UserPromptClamp>
      <p>Long prompt</p>
    </UserPromptClamp>,
  );
  const frame = container.querySelector(".acp-message__clamp")!;
  expect(frame).not.toHaveAttribute("data-expanded");
  fireEvent.click(screen.getByRole("button", { name: "Expand" }));
  expect(frame).toHaveAttribute("data-expanded");
  expect(screen.queryByRole("button", { name: "Expand" })).toBeNull();
  expect(frame).toHaveTextContent("Long prompt");
});

