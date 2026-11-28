import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";

import { resetBrowserDesktopForTests } from "../../tests/ui/simulator/browserDesktop";
import { browserRef } from "../../tests/ui/simulator/browserWorkspaceFixture";
import { useWorkbenchStore } from "../app/store";
import { settleLazyModules } from "../test/settleLazyModules";
import { stubMatchMedia } from "../test/viewport";
import { Workbench } from "./Workbench";
import { SourceControlView } from "./SourceControlView";
import { writeWorkbenchLayout } from "./workbenchLayoutStorage";

const initialState = useWorkbenchStore.getState();
// A modified file in the simulated repository.
const resource = browserRef("src/workbench/Workbench.tsx");

async function open(kind: "file" | "diff" | "chat") {
  const state = useWorkbenchStore.getState();
  if (kind === "file") await state.openFile(resource);
  else if (kind === "diff") await state.openDiff(resource);
  else await state.activateTab("tab-chat");
}

beforeEach(async () => {
  localStorage.clear();
  resetBrowserDesktopForTests();
  stubMatchMedia();
  // jsdom has no layout scrolling (a platform edge).
  Element.prototype.scrollIntoView = vi.fn();
  writeWorkbenchLayout({ windowMode: "editor" });
  await useWorkbenchStore.getState().initialize();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useWorkbenchStore.setState(initialState, true);
  resetBrowserDesktopForTests();
  localStorage.clear();
});

describe("Workbench repository mutation errors", () => {
  it("owns the mutation explanation once in Source Control with no editor overlay", async () => {
    await open("file");
    useWorkbenchStore.setState({
      repositoryMutationError: {
        resource,
        action: "stage",
        kind: "failed",
        message: "Git index is locked",
      },
    });
    const { container } = render(
      <>
        <Workbench />
        <aside aria-label="Source Control test scope">
          <SourceControlView />
        </aside>
      </>,
    );
    await settleLazyModules();
    const sidebar = within(
      screen.getByRole("complementary", { name: "Source Control test scope" }),
    );
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(sidebar.getByRole("alert")).toHaveTextContent(
      "Source Control could not stage src/workbench/Workbench.tsx.",
    );
    fireEvent.click(sidebar.getByRole("button", { name: "Details" }));
    expect(screen.getAllByText("Git index is locked")).toHaveLength(1);
    expect(container.querySelector(".active-canvas [role=alert]")).toBeNull();
  });
  it.each(["file", "diff"] as const)(
    "links the active %s to the Source Control issue without an editor alert",
    async (kind) => {
      await open(kind);
      useWorkbenchStore.setState({
        repositoryMutationError: {
          resource,
          action: "stage",
          kind: "failed",
          message: "Git index is locked",
        },
        error: null,
      });

      render(<Workbench />);
      await settleLazyModules();

      expect(screen.queryByRole("alert")).toBeNull();
      expect(screen.queryByText("Git index is locked")).toBeNull();
      fireEvent.click(
        screen.getByRole("button", { name: "Show in Source Control" }),
      );
      expect(useWorkbenchStore.getState()).toMatchObject({
        sidebarView: "sourceControl",
        sidebarOpen: true,
      });
      // With Source Control showing, the editor no longer points at it.
      expect(
        screen.queryByRole("button", { name: "Show in Source Control" }),
      ).toBeNull();
    },
  );

  it("does not project a repository mutation error into an active Chat", async () => {
    await open("chat");
    useWorkbenchStore.setState({
      repositoryMutationError: {
        resource,
        action: "stage",
        kind: "failed",
        message: "Git index is locked",
      },
      error: null,
    });

    render(<Workbench />);
    await settleLazyModules();

    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("links containment failures without repeating their explanation in the editor", async () => {
    await open("file");
    useWorkbenchStore.setState({
      repositoryMutationError: {
        resource,
        action: "stage",
        kind: "containment",
        message: "Git termination is proven, but reap did not converge",
      },
      error: null,
    });

    render(<Workbench />);
    await settleLazyModules();

    expect(
      screen.getByRole("button", { name: "Show in Source Control" }),
    ).toBeVisible();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(
      screen.queryByText(
        "Git termination is proven, but reap did not converge",
      ),
    ).toBeNull();
  });
});
