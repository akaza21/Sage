import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { resetBrowserDesktopForTests } from "../../tests/ui/simulator/browserDesktop";
import { useWorkbenchStore } from "../app/store";
import { settleLazyModules } from "../test/settleLazyModules";
import AgentWorkbenchBody from "./AgentWorkbenchBodyView";
import { agentWorkbenchLayout } from "./agentWorkbenchLayout";

const initialState = useWorkbenchStore.getState();

beforeEach(async () => {
  resetBrowserDesktopForTests();
  await useWorkbenchStore.getState().initialize();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useWorkbenchStore.setState(initialState, true);
  resetBrowserDesktopForTests();
});

it("releases the Chat and rail after an external collapse of maximized resources", async () => {
  function WorkbenchBody() {
    const [expanded, setExpanded] = useState(true);
    const [maximized, setMaximized] = useState(false);
    if (!expanded && maximized) setMaximized(false);
    return (
      <AgentWorkbenchBody
        layout={agentWorkbenchLayout({
          viewportWidth: 1600,
          artifactExpanded: expanded,
        })}
        style={undefined}
        drawerOpen={false}
        onExpandNavigation={() => undefined}
        centerVisible={!expanded || !maximized}
        artifactMaximized={maximized}
        onArtifactMaximizedChange={setMaximized}
        artifactExpanded={expanded}
        onArtifactExpandedChange={setExpanded}
        onAgentLeftRailWidthChange={() => undefined}
        onAgentArtifactWidthChange={() => undefined}
        onOpenArtifactInEditor={() => undefined}
      />
    );
  }
  const view = render(<WorkbenchBody />);
  await settleLazyModules();
  const rail = view.container.querySelector("aside.project-sidebar");
  fireEvent.click(screen.getByRole("button", { name: "Expand resource pane" }));
  expect(rail).toHaveAttribute("inert");
  // Escape collapses the pane from outside its maximize control, so the
  // maximized flag is cleared by the owner, not by the control.
  fireEvent.keyDown(
    screen.getByRole("button", { name: "Restore resource pane" }),
    { key: "Escape" },
  );
  expect(rail).not.toHaveAttribute("inert");
  expect(view.container.querySelector(".center-region")).not.toHaveAttribute(
    "inert",
  );
});
