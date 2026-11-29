import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentPaneViews } from "../../../workbench/agentPaneViews";
import MermaidEntry, { MermaidFigure } from "./MermaidFigure";

const mermaidMock = vi.hoisted(() => ({
  initialize: vi.fn(),
  render: vi.fn(),
}));

vi.mock("mermaid", () => ({
  default: mermaidMock,
}));

beforeEach(() => {
  mermaidMock.initialize.mockReset();
  mermaidMock.render.mockReset();
  mermaidMock.render.mockImplementation(
    async (_id: string, source: string) => ({
      svg: `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 360 180" style="max-width:360px"><g><rect x="10" y="10" width="100" height="40" onclick="alert(1)"/><text x="60" y="34">${source.split("\n")[1] ?? "Node"}</text></g><script>alert(1)</script></svg>`,
    }),
  );
  useAgentPaneViews.setState({
    views: [],
    selected: null,
    tab: null,
    opened: 0,
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("Lazy MermaidFigure rendering", () => {
  it("renders lazily through mermaid strict mode, sanitizes SVG, and avoids forcing a tabIndex", async () => {
    render(<MermaidFigure source={"flowchart LR\nA[Start] --> B[Done]"} />);

    const region = screen.getByRole("region", {
      name: /Diagram:.*scroll area/i,
    });
    expect(region).not.toHaveAttribute("tabindex");

    const svg = await screen.findByRole("img", { name: "Mermaid diagram" });
    expect(svg).toHaveAttribute("width", "360");
    expect(svg).toHaveAttribute("viewBox", "0 0 360 180");
    expect(svg.style.getPropertyValue("--mermaid-width")).toBe("360px");
    expect(svg.innerHTML).not.toContain("<script");
    expect(svg.innerHTML).not.toContain("onclick");

    expect(mermaidMock.initialize).toHaveBeenCalledWith(
      expect.objectContaining({
        startOnLoad: false,
        securityLevel: "strict",
        htmlLabels: false,
      }),
    );
  });

  it("supports copy source and fails closed for script tags or mermaid parse errors", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });

    const { rerender } = render(
      <MermaidFigure source={"sequenceDiagram\nUser->>Sage: Hello"} />,
    );
    await screen.findByRole("img", { name: "Mermaid sequence diagram" });
    fireEvent.click(
      screen.getByRole("button", { name: "Copy diagram source" }),
    );
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent("Copied"),
    );
    expect(writeText).toHaveBeenCalledWith(
      "sequenceDiagram\nUser->>Sage: Hello",
    );

    rerender(
      <MermaidFigure source={"graph TD\nA[<script>bad</script>] --> B"} />,
    );
    expect(screen.queryByRole("img")).toBeNull();
    expect(screen.getByText(/could not be drawn/i)).toBeVisible();
  });

  it("opens chat diagram cards cleanly in the right pane without loading mermaid upfront", () => {
    render(
      <div data-chat-id="chat-d">
        <MermaidEntry source={"erDiagram\nORDER ||--o{ LINE : has"} card />
      </div>,
    );
    expect(mermaidMock.render).not.toHaveBeenCalled();
    fireEvent.click(
      screen.getByRole("button", { name: /Open ER diagram in the side pane/i }),
    );
    const { views, selected } = useAgentPaneViews.getState();
    expect(views).toEqual([
      expect.objectContaining({
        chatId: "chat-d",
        kind: "diagram",
        title: "ER diagram",
      }),
    ]);
    expect(selected).toBe(views[0].id);
  });
});
