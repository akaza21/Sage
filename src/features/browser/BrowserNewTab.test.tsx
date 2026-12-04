import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { BrowserNewTab } from "./BrowserNewTab";
import { BrowserNewTabHistorySections } from "./BrowserNewTabHistory";

afterEach(cleanup);

it("offers Sage tools with real shortcuts and no invented history", () => {
  const onTool = vi.fn();
  const onOpenArtifacts = vi.fn();
  render(
    <BrowserNewTab
      suggestions={[]}
      onNavigate={vi.fn()}
      onNewTab={vi.fn()}
      onOpenArtifacts={onOpenArtifacts}
      artifactsCount={2}
      onTool={onTool}
      chatAvailable
      sideChatAvailable={false}
      terminalAvailable
    />,
  );
  for (const [name, shortcut, tool] of [
    ["Changes", "Control+Shift+G Meta+Shift+G", "changes"],
    ["Terminal", "Control+` Meta+`", "terminal"],
    ["Files", "Control+P Meta+P", "files"],
  ]) {
    const button = screen.getByRole("button", { name });
    expect(button).toHaveAttribute("aria-keyshortcuts", shortcut);
    fireEvent.click(button);
    expect(onTool).toHaveBeenLastCalledWith(tool);
  }
  const artifacts = screen.getByRole("button", { name: "Artifacts" });
  expect(artifacts).toBeEnabled();
  fireEvent.click(artifacts);
  expect(onOpenArtifacts).toHaveBeenCalledOnce();
  expect(screen.getByRole("button", { name: "Side chat" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Browser tab" })).toBeEnabled();
  expect(screen.queryByText("Suggested")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Terminal options" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Open terminal dock" }));
  expect(onTool).toHaveBeenLastCalledWith("terminal");
});

it("navigates supplied history and opens a real new page", () => {
  const onNavigate = vi.fn();
  const onNewTab = vi.fn();
  render(
    <BrowserNewTab
      suggestions={[{ url: "https://example.com/", title: "Example Domain" }]}
      onNavigate={onNavigate}
      onNewTab={onNewTab}
      onTool={vi.fn()}
      chatAvailable
      sideChatAvailable
      terminalAvailable={false}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Example Domain" }));
  expect(onNavigate).toHaveBeenCalledWith("https://example.com/");
  fireEvent.click(screen.getByRole("button", { name: "Browser tab" }));
  expect(onNewTab).toHaveBeenCalledOnce();
  expect(screen.getByRole("button", { name: "Terminal" })).toBeDisabled();
});

it("disables chat-bound launchers on a draft while keeping Terminal and New page usable", () => {
  render(
    <BrowserNewTab
      suggestions={[]}
      onNavigate={vi.fn()}
      onNewTab={vi.fn()}
      onTool={vi.fn()}
      chatAvailable={false}
      sideChatAvailable
      terminalAvailable
    />,
  );
  for (const name of ["Changes", "Files", "Side chat", "Artifacts"]) {
    const button = screen.getByRole("button", { name });
    expect(button).toBeDisabled();
    expect(button).toHaveAttribute("title", "Open a chat in Agent mode first");
  }
  expect(screen.getByRole("button", { name: "Terminal" })).toBeEnabled();
  expect(screen.getByRole("button", { name: "Browser tab" })).toBeEnabled();
});

it("renders frequently visited and recently visited history with navigation and Full history action", async () => {
  const onNavigate = vi.fn();
  const onOpenHistory = vi.fn();
  const now = Date.now();
  render(
    <BrowserNewTab
      suggestions={[{ url: "https://fallback.example/", title: "Fallback" }]}
      onNavigate={onNavigate}
      onNewTab={vi.fn()}
      onTool={vi.fn()}
      chatAvailable
      sideChatAvailable
      terminalAvailable
    >
      <BrowserNewTabHistorySections
        history={{
          frequent: [
            {
              url: "https://docs.rs/tokio",
              title: "Tokio Docs",
              favicon: null,
              visitCount: 7,
              lastVisitedAt: now - 60_000,
            },
          ],
          recent: [
            {
              id: 42,
              url: "https://github.com/sage/app",
              title: "Sage Repo",
              favicon: null,
              visitedAt: now - 5 * 60_000,
            },
          ],
        }}
        onNavigate={onNavigate}
        onOpenHistory={onOpenHistory}
      />
    </BrowserNewTab>,
  );
  expect(await screen.findByText("Frequently visited")).toBeTruthy();
  expect(screen.getByText("Recently visited")).toBeTruthy();
  expect(screen.queryByText("Suggested")).toBeNull();
  expect(screen.getByLabelText("7 visits")).toHaveTextContent("7×");

  fireEvent.click(screen.getByTitle("Tokio Docs — https://docs.rs/tokio"));
  expect(onNavigate).toHaveBeenCalledWith("https://docs.rs/tokio");

  fireEvent.click(screen.getByTitle("https://github.com/sage/app"));
  expect(onNavigate).toHaveBeenCalledWith("https://github.com/sage/app");

  fireEvent.click(screen.getByRole("button", { name: "Full history" }));
  expect(onOpenHistory).toHaveBeenCalledOnce();
});
