import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { HarnessDefinition } from "../../domain/harness";
import { HarnessVersionDetails } from "./HarnessConfigDrawer";
import { harness } from "../../test/__tests__/factories";

const claude: HarnessDefinition = harness({
  id: "claude-code",
  name: "Claude Code",
  bindingId: "claude-code-sdk",
  version: "2.1.300",
  boundVersion: "2.1.300",
  latestVersion: "2.1.330",
  update: {
    latestVersion: "2.1.330",
    command: "npm install -g @anthropic-ai/claude-code@latest",
    unlocks: ["reload-plugins"],
  },
});

describe("HarnessVersionDetails", () => {
  it("shows installed and latest releases and lists what an update adds", () => {
    render(<HarnessVersionDetails harness={claude} />);
    expect(
      screen.getByText(
        "Installed 2.1.300 · Sage runs 2.1.300 · Latest 2.1.330",
      ),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("list", { name: "Claude Code 2.1.330 adds" }),
    ).toHaveTextContent("/reload-plugins");
  });

  it("shows nothing running while unavailable, and no list without a check", () => {
    render(
      <HarnessVersionDetails
        harness={{
          ...claude,
          installState: "unavailable",
          bindingId: null,
          unavailableReason: "versionTooOld",
          latestVersion: null,
          update: null,
        }}
      />,
    );
    expect(
      screen.getByText(
        "Installed 2.1.300 · Sage runs nothing yet · Latest not checked",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByRole("list")).toBeNull();
  });
});
