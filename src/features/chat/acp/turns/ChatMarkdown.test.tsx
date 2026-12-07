import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { ChatMarkdown } from "./ChatMarkdown";
import { resourceKey } from "../../../../domain/resourceIdentity";
import {
  MAX_MARKDOWN_PREVIEW_BLOCKS,
  renderMarkdownPreview,
} from "../../../files/markdown/markdownPreview";
import * as markdownPreview from "../../../files/markdown/markdownPreview";
import { acpDesktop } from "../../../../services/acpDesktop";
import {
  agentArtifactOwnerIsCurrent,
  openAgentArtifact,
  openAgentFolderInEditor,
} from "../../../../app/chat/openAgentArtifact";
import { useWorkbenchStore } from "../../../../app/store";
import { useAgentPaneViews } from "../../../../shared/state/agentPaneViews";
import { useChatArtifactsStore } from "../../../../shared/state/chatArtifactsStore";
import type { AgentArtifactOwner } from "../../../../domain/agentArtifact";

vi.mock("../../../../app/chat/openAgentArtifact", () => ({
  openAgentArtifact: vi.fn().mockResolvedValue(true),
  openAgentFolderInEditor: vi.fn().mockReturnValue(true),
  agentArtifactOwnerIsCurrent: vi.fn().mockReturnValue(true),
}));

describe("ChatMarkdown stream fade", () => {
  it("finishes the fade of blocks present at mount and leaves later blocks to animate", () => {
    const finished: string[] = [];
    const fake = (name: string) =>
      ({
        animationName: name,
        finish: () => finished.push(name),
      }) as unknown as Animation;
    const original = Element.prototype.getAnimations;
    Element.prototype.getAnimations = function () {
      return [fake("acp-stream-in"), fake("sage-dot-bounce")];
    };
    try {
      const view = render(<ChatMarkdown text={"one\n\ntwo"} streaming />);
      expect(finished).toEqual(["acp-stream-in"]);
      view.rerender(<ChatMarkdown text={"one\n\ntwo\n\nthree"} streaming />);
      expect(finished).toEqual(["acp-stream-in"]);
    } finally {
      Element.prototype.getAnimations = original;
    }
  });
});

describe("ChatMarkdown code blocks", () => {
  it("normalizes CRLF lists and fenced source in both Chat and Editor", async () => {
    const { FileMarkdownPreview } =
      await import("../../../files/markdown/FileMarkdownPreview");
    const text =
      "- first\r\n- second\r\n\r\n```python\r\nprint(1)\r\nprint(2)\r\n```";
    for (const component of [
      <ChatMarkdown text={text} />,
      <FileMarkdownPreview source={text} />,
    ]) {
      const { container, unmount } = render(component);
      expect(container.querySelectorAll("ul")).toHaveLength(1);
      expect(container.querySelectorAll("li")).toHaveLength(2);
      expect(container.querySelector("pre")?.textContent).toBe(
        "print(1)\nprint(2)",
      );
      unmount();
    }
  });
  it("strips README HTML tags but retains inner text and literal code in Chat and Editor", async () => {
    const { FileMarkdownPreview } =
      await import("../../../files/markdown/FileMarkdownPreview");
    const text =
      '<details open><summary>**Setup**</summary>Use <br/>[readme](README.md) <img src="badge.svg" alt="badge"> and `<img>`; 2 < 3 > 1.</details>';
    expect(renderMarkdownPreview(text).fileLinks).toMatchObject([
      { label: "readme", destination: "README.md" },
    ]);
    for (const component of [
      <ChatMarkdown text={text} />,
      <FileMarkdownPreview source={text} />,
    ]) {
      const { container, unmount } = render(component);
      expect(container.querySelector("p")).toHaveTextContent(
        "SetupUse readme and <img>; 2 < 3 > 1.",
      );
      expect(container.querySelector("strong")).toHaveTextContent("Setup");
      expect(container.querySelector("code")).toHaveTextContent("<img>");
      expect(container.querySelector("details, summary, br, img")).toBeNull();
      unmount();
    }
  });
  it("retains script and style body text without swallowing prose or a later fence", async () => {
    const { FileMarkdownPreview } =
      await import("../../../files/markdown/FileMarkdownPreview");
    const text =
      "Mention <script>run()</script> and <style>body{}</style> safely. Bare <script> and <style> remain safe.\n\n```html\n<script>literal</script>\n<style>literal</style>\n```\n\nAfterwards.";
    for (const component of [
      <ChatMarkdown text={text} />,
      <FileMarkdownPreview source={text} />,
    ]) {
      const { container, unmount } = render(component);
      expect(container.querySelector("p")).toHaveTextContent(
        "Mention run() and body{} safely. Bare and remain safe.",
      );
      expect(container.querySelector("pre")?.textContent).toBe(
        "<script>literal</script>\n<style>literal</style>",
      );
      expect(container.querySelector("script, style")).toBeNull();
      expect(screen.getByText("Afterwards.")).toBeVisible();
      unmount();
    }
  });
  it("names table regions from their header cells", () => {
    render(<ChatMarkdown text={"| Name | Value |\n| - | - |\n| x | y |"} />);
    expect(screen.getByRole("region", { name: "Name, Value" })).toBeVisible();
  });
  it("bounds table region names without truncating visible headers in Chat and Editor", async () => {
    const { FileMarkdownPreview } =
      await import("../../../files/markdown/FileMarkdownPreview");
    for (const [text, name, header] of [
      [
        "| One | Two | Three | Four |\n| - | - | - | - |",
        "One, Two, Three",
        "Four",
      ],
      [`| ${"A".repeat(300)} |\n| - |`, "A".repeat(128), "A".repeat(300)],
    ]) {
      for (const component of [
        <ChatMarkdown text={text} />,
        <FileMarkdownPreview source={text} />,
      ]) {
        const { unmount } = render(component);
        expect(screen.getByRole("region", { name })).toBeVisible();
        expect(
          screen.getByRole("columnheader", { name: header }),
        ).toBeVisible();
        unmount();
      }
    }
  });
  it("copies a longer HTML fence without executing its shorter backtick line", async () => {
    const source = "```\n<script>run()</script>\n<style>body {}</style>";
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const { container } = render(
      <ChatMarkdown text={`\`\`\`\`html\n${source}\n\`\`\`\``} />,
    );
    expect(container.querySelector("code")?.textContent).toBe(source);
    expect(container.querySelector("script, style")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    expect(writeText).toHaveBeenCalledWith(source);
    expect(await screen.findByText("Copied")).toBeVisible();
  });

  it.each(["denied", "stale"])(
    "does not jump to a line after %s file admission",
    async (outcome) => {
      vi.spyOn(acpDesktop, "resolveChatFileReference").mockResolvedValue({
        resource: { rootId: "root-a", relativePath: "README.md" },
        lineNumber: 12,
      });
      if (outcome === "denied")
        vi.mocked(openAgentArtifact).mockResolvedValueOnce(false);
      else vi.mocked(agentArtifactOwnerIsCurrent).mockReturnValueOnce(false);
      const jump = vi
        .spyOn(useWorkbenchStore.getState(), "openFileLocation")
        .mockResolvedValue();
      render(
        <ChatMarkdown
          text="**[readme](README.md:12)**"
          fileReferenceOwner={
            {
              projectId: "project-a",
              chatId: "chat-a",
              sessionId: "session-a",
            } as AgentArtifactOwner
          }
        />,
      );
      fireEvent.click(
        await screen.findByRole("button", { name: "Open README.md" }),
      );
      await Promise.resolve();
      expect(jump).not.toHaveBeenCalled();
    },
  );
  it("preserves adjacent literal inline code in Chat and Editor", async () => {
    const { FileMarkdownPreview } =
      await import("../../../files/markdown/FileMarkdownPreview");
    const text = "Use `<div>` and `a  b`.";
    for (const component of [
      <ChatMarkdown text={text} />,
      <FileMarkdownPreview source={text} />,
    ]) {
      const { container, unmount } = render(component);
      expect(
        [...container.querySelectorAll("code")].map(
          (element) => element.textContent,
        ),
      ).toEqual(["<div>", "a  b"]);
      unmount();
    }
  });
  it("nests emphasis inside strong and keeps inline code literal", () => {
    const { container } = render(
      <ChatMarkdown text="**strong and *nested*** with `**literal**`" />,
    );
    expect(container.querySelector("strong em")).toHaveTextContent("nested");
    expect(container.querySelector("code")).toHaveTextContent("**literal**");
  });
  it("renders shared semantic formatting and table cells in Chat and Editor preview", async () => {
    const { FileMarkdownPreview } =
      await import("../../../files/markdown/FileMarkdownPreview");
    const text =
      "# Heading\n\n**strong** and *emphasis* with `inline`\n\n2. ordered\n\n| Name | Value |\n| :--- | ---: |\n| **SQLite** | a\\|b |";
    for (const component of [
      <ChatMarkdown text={text} />,
      <FileMarkdownPreview source={text} />,
    ]) {
      const { container, unmount } = render(component);
      expect(screen.getByRole("heading", { name: "Heading" })).toBeVisible();
      expect(container.querySelector("strong")).toHaveTextContent("strong");
      expect(container.querySelector("em")).toHaveTextContent("emphasis");
      expect(container.querySelector("code")).toHaveTextContent("inline");
      expect(container.querySelector("ol")).toHaveAttribute("start", "2");
      expect(screen.getByRole("columnheader", { name: "Name" })).toHaveStyle({
        textAlign: "left",
      });
      expect(screen.getByRole("cell", { name: "a|b" })).toHaveStyle({
        textAlign: "right",
      });
      unmount();
    }
  });

  it("keeps unlabelled cards unlabelled and wrap independent per fence", () => {
    render(
      <ChatMarkdown text={"```\nfirst\n```\n\n```unknown\nsecond\n```"} />,
    );
    expect(screen.queryByText("Code")).toBeNull();
    const controls = screen.getAllByRole("button", { name: "Wrap code" });
    expect(controls[0]).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(controls[0]);
    expect(controls[0]).toHaveAttribute("aria-pressed", "true");
    expect(controls[1]).toHaveAttribute("aria-pressed", "false");
  });

  it("copies fenced HTML literally and reports clipboard rejection truthfully", async () => {
    const source = "<script>run()</script>\n  <style>body {}</style>  ";
    const writeText = vi.fn().mockRejectedValue(new Error("denied"));
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const { container } = render(
      <ChatMarkdown text={`\`\`\`html\n${source}\n\`\`\``} />,
    );
    expect(container.querySelector("script, style")).toBeNull();
    expect(container.querySelector("pre")).toHaveTextContent(
      "<script>run()</script>",
    );
    fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    expect(writeText).toHaveBeenCalledWith(source);
    expect(await screen.findByRole("status")).toHaveTextContent("Copy failed");
    expect(screen.queryByText("Copied")).toBeNull();
  });

  it("preserves resolved links inside strong text and table cells", async () => {
    vi.spyOn(acpDesktop, "resolveChatFileReference").mockResolvedValue({
      resource: { rootId: "root-a", relativePath: "README.md" },
      lineNumber: 7,
    });
    const owner = {
      projectId: "project-a",
      chatId: "chat-a",
      sessionId: "session-a",
    } as AgentArtifactOwner;
    render(
      <ChatMarkdown
        text={
          "**[readme](README.md:7)**\n\n| File |\n| --- |\n| *[readme](README.md:7)* |"
        }
        fileReferenceOwner={owner}
      />,
    );
    const links = await screen.findAllByRole("button", {
      name: "Open README.md",
    });
    expect(links).toHaveLength(2);
    expect(links[0].closest("strong")).not.toBeNull();
    expect(links[1].closest("td")?.querySelector("em")).not.toBeNull();
  });
  it("opens a natively resolved assistant file link through Chat admission", async () => {
    const resource = { rootId: "root-a", relativePath: "README.md" };
    vi.spyOn(acpDesktop, "resolveChatFileReference").mockResolvedValue({
      resource,
      lineNumber: 12,
    });
    const owner = {
      projectId: "project-a",
      chatId: "chat-a",
      sessionId: "session-a",
    } as AgentArtifactOwner;
    const openFileLocation = vi
      .spyOn(useWorkbenchStore.getState(), "openFileLocation")
      .mockResolvedValue();
    render(
      <ChatMarkdown
        text="See [README.md](README.md:12)"
        fileReferenceOwner={owner}
      />,
    );

    fireEvent.click(
      await screen.findByRole("button", { name: "Open README.md" }),
    );
    expect(acpDesktop.resolveChatFileReference).toHaveBeenCalledWith(
      "project-a",
      "README.md:12",
    );
    expect(openAgentArtifact).toHaveBeenCalledWith({
      owner,
      target: "file",
      resource,
    });
    await waitFor(() =>
      expect(openFileLocation).toHaveBeenCalledWith({
        projectId: "project-a",
        transitionEpoch: useWorkbenchStore.getState().nativeTransitionEpoch,
        resource,
        lineNumber: 12,
        columnNumber: 1,
        selection: { kind: "caret" },
      }),
    );
  });
  it("keeps a repeated plain label inert before the inline link", async () => {
    vi.spyOn(acpDesktop, "resolveChatFileReference").mockResolvedValue({
      resource: { rootId: "root-a", relativePath: "README.md" },
      lineNumber: null,
    });
    const owner = {
      projectId: "project-a",
      chatId: "chat-a",
      sessionId: "session-a",
    } as AgentArtifactOwner;
    render(
      <ChatMarkdown
        text="README.md then [README.md](README.md)"
        fileReferenceOwner={owner}
      />,
    );

    const link = await screen.findByRole("button", { name: "Open README.md" });
    expect(link.previousSibling?.textContent).toBe("README.md then ");
    expect(link.parentElement?.textContent).toBe("README.md then README.md");
  });
  it("labels the language and copies the exact retained source", async () => {
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    render(<ChatMarkdown text={"```ts\nconst answer = 42;\n```"} />);

    expect(
      screen.getByRole("region", { name: "TypeScript code" }),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Copy code" }));

    expect(writeText).toHaveBeenCalledWith("const answer = 42;");
    expect(await screen.findByText("Copied")).toBeInTheDocument();
  });

  it("shows a Chat diagram as a card that opens it in the side pane", async () => {
    const source = "sequenceDiagram\nA->>B: hi";
    render(
      <div data-chat-id="chat-a">
        <ChatMarkdown text={"```mermaid\n" + source + "\n```"} />
      </div>,
    );
    fireEvent.click(
      await screen.findByRole("button", {
        name: "Open Sequence diagram in the side pane",
      }),
    );
    expect(screen.queryByRole("img", { name: /Mermaid/ })).toBeNull();
    const { views, selected } = useAgentPaneViews.getState();
    expect(views).toMatchObject([
      { chatId: "chat-a", kind: "diagram", title: "Sequence diagram", source },
    ]);
    expect(selected).toBe(views[0].id);
    useAgentPaneViews.setState({ views: [], selected: null, opened: 0 });
  });

  it("keeps the diagram and its copy action out of the message", async () => {
    render(<ChatMarkdown text={"```mermaid\ngraph TD\nA --> B\n```"} />);
    await screen.findByRole("button", {
      name: "Open Flowchart in the side pane",
    });
    expect(screen.queryByRole("img", { name: /Mermaid/ })).toBeNull();
    expect(
      screen.queryByRole("button", { name: "Copy diagram source" }),
    ).toBeNull();
  });

  it("keeps an unfinished streaming Mermaid fence as receiving source", () => {
    const { rerender } = render(
      <ChatMarkdown text={"```mermaid\ngraph TD\nA -->"} streaming />,
    );

    expect(
      screen.getByRole("region", { name: "Mermaid code" }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("status", { name: "Receiving diagram source" }),
    ).toBeVisible();
    expect(screen.queryByRole("img", { name: /Mermaid/ })).toBeNull();
    expect(screen.queryByText(/could not be drawn/i)).toBeNull();

    rerender(
      <ChatMarkdown text={"```mermaid\ngraph TD\nA --> B\n```"} streaming />,
    );
    expect(
      screen.queryByRole("status", { name: "Receiving diagram source" }),
    ).toBeNull();
  });

  it("does not mark a closed retained Mermaid block as receiving when later source is capped", () => {
    const text = [
      "```mermaid",
      "graph TD",
      "A --> B",
      "```",
      ...Array.from(
        { length: MAX_MARKDOWN_PREVIEW_BLOCKS },
        (_, index) => `\n# Block ${index}`,
      ),
      "\n```mermaid\ngraph TD\nC -->",
    ].join("\n");
    expect(renderMarkdownPreview(text).truncated).toBe(true);
    render(<ChatMarkdown text={text} streaming />);
    expect(
      screen.queryByRole("status", { name: "Receiving diagram source" }),
    ).toBeNull();
  });

  it("parses only when exact markdown text changes", () => {
    const parse = vi.spyOn(markdownPreview, "renderMarkdownPreview");
    const { rerender } = render(<ChatMarkdown text="Retained text" />);
    expect(parse).toHaveBeenCalledTimes(1);
    rerender(<ChatMarkdown text="Retained text" />);
    expect(parse).toHaveBeenCalledTimes(1);
    rerender(<ChatMarkdown text="Revised text" />);
    expect(parse).toHaveBeenCalledTimes(2);
  });
});

describe("ChatMarkdown line breaks", () => {
  it("keeps an answer's single line breaks inside its paragraph", () => {
    const { container } = render(
      <ChatMarkdown
        text={"Roses are red,  \nviolets are blue,\n  **sugar** is sweet"}
      />,
    );
    const paragraphs = container.querySelectorAll(".acp-markdown p");
    expect(paragraphs).toHaveLength(1);
    expect(paragraphs[0].textContent).toBe(
      "Roses are red,\nviolets are blue,\nsugar is sweet",
    );
    expect(paragraphs[0].querySelector("strong")).toHaveTextContent("sugar");
  });
});

it("reads a line ending inside a code span as a space", () => {
  const { container } = render(
    <ChatMarkdown text={"Run `npm\nrun check` now"} />,
  );
  expect(container.querySelector(".acp-markdown p code")?.textContent).toBe(
    "npm run check",
  );
});

describe("ChatMarkdown inline code file and folder chips", () => {
  const owner: AgentArtifactOwner = {
    projectId: "project-inline",
    chatId: "chat-inline",
    sessionId: "session-inline",
  } as AgentArtifactOwner;

  it("renders verified inline file:line and folder chips, skips missing/ignored paths, and routes to Editor", async () => {
    const initialStore = useWorkbenchStore.getState();
    try {
      useWorkbenchStore.setState({
        project: {
          id: "project-inline",
          name: "Sage",
          roots: [
            {
              id: "root-inline",
              name: "sage",
              ordinal: 0,
              availability: "available",
              message: null,
            },
          ],
        },
        directoryListings: {
          [resourceKey({ rootId: "root-inline", relativePath: "src" })]: {
            phase: "ready",
            value: {
              entries: [
                {
                  kind: "directory",
                  name: "features",
                  resource: {
                    rootId: "root-inline",
                    relativePath: "src/features",
                  },
                },
              ],
              truncated: false,
            },
          },
        } as ReturnType<typeof useWorkbenchStore.getState>["directoryListings"],
      });
      const resolve = vi
        .spyOn(acpDesktop, "resolveChatFileReference")
        .mockImplementation(async (_projectId, dest) => {
          if (dest === "src/app/store.ts:42") {
            return {
              resource: {
                rootId: "root-inline",
                relativePath: "src/app/store.ts",
              },
              lineNumber: 42,
            };
          }
          if (dest === "ComposerAttachments.tsx") {
            return {
              resource: {
                rootId: "root-inline",
                relativePath: "src/features/chat/ComposerAttachments.tsx",
              },
              lineNumber: null,
            };
          }
          return null;
        });
      const openLoc = vi
        .spyOn(useWorkbenchStore.getState(), "openFileLocation")
        .mockResolvedValue();

      render(
        <ChatMarkdown
          text={
            "See `src/app/store.ts:42`, `ComposerAttachments.tsx`, `src/features/`, `node_modules/pkg/index.js`, and `missing/file.ts`."
          }
          fileReferenceOwner={owner}
        />,
      );

      const fileChip = await screen.findByRole("button", {
        name: "Open src/app/store.ts",
      });
      const baseChip = await screen.findByRole("button", {
        name: "Open src/features/chat/ComposerAttachments.tsx",
      });
      const folderChip = await screen.findByRole("button", {
        name: "Open folder src/features",
      });
      expect(baseChip).toHaveTextContent("ComposerAttachments.tsx");
      expect(
        screen.queryByRole("button", { name: /node_modules|missing/ }),
      ).toBeNull();
      expect(resolve).not.toHaveBeenCalledWith(
        "project-inline",
        "node_modules/pkg/index.js",
      );

      fireEvent.click(fileChip);
      await waitFor(() =>
        expect(openAgentArtifact).toHaveBeenCalledWith({
          owner,
          target: "file",
          resource: { rootId: "root-inline", relativePath: "src/app/store.ts" },
        }),
      );
      await waitFor(() =>
        expect(openLoc).toHaveBeenCalledWith(
          expect.objectContaining({
            lineNumber: 42,
            resource: {
              rootId: "root-inline",
              relativePath: "src/app/store.ts",
            },
          }),
        ),
      );

      fireEvent.click(folderChip);
      expect(openAgentFolderInEditor).toHaveBeenCalledWith(owner, {
        rootId: "root-inline",
        relativePath: "src/features",
      });
    } finally {
      useWorkbenchStore.setState(initialStore, true);
    }
  });

  it("caps inline code candidate resolution at 32 unique paths per message", async () => {
    const resolve = vi
      .spyOn(acpDesktop, "resolveChatFileReference")
      .mockResolvedValue(null);
    const items = Array.from({ length: 40 }, (_, i) => `\`src/f${i}.ts\``).join(
      " ",
    );
    render(<ChatMarkdown text={items} fileReferenceOwner={owner} />);
    await waitFor(() => expect(resolve).toHaveBeenCalledTimes(32));
  });

  it("opens inline artifact links and inline artifact code chips in the right pane", () => {
    useAgentPaneViews.setState({
      views: [],
      selected: null,
      tab: null,
      opened: 0,
    });
    useChatArtifactsStore.setState({
      artifactsByChat: {
        "chat-inline": [
          {
            id: "plan-inline-1",
            projectId: "project-inline",
            chatId: "chat-inline",
            turnId: "turn-1",
            title: "Migration Plan",
            kind: "markdown",
            summary: "Plan summary",
            actionable: true,
            version: 1,
            unresolvedAnnotationCount: 0,
            resolvedAnnotationCount: 0,
            createdAt: 100,
            updatedAt: 100,
            filePath: null,
          },
        ],
      },
      autoOpenArtifacts: true,
      preferencesLoaded: true,
    });
    render(
      <ChatMarkdown
        text={
          "See [Migration Plan](artifact:plan-inline-1) and `artifact:plan-inline-1`."
        }
        fileReferenceOwner={
          {
            projectId: "project-inline",
            chatId: "chat-inline",
            sessionId: "session-inline",
          } as AgentArtifactOwner
        }
      />,
    );
    const buttons = screen.getAllByRole("button", {
      name: "Open artifact Migration Plan",
    });
    expect(buttons).toHaveLength(2);
    fireEvent.click(buttons[0]);
    const pane = useAgentPaneViews.getState();
    expect(pane.views).toEqual([
      expect.objectContaining({
        chatId: "chat-inline",
        kind: "artifact",
        title: "Migration Plan",
        source: "plan-inline-1",
      }),
    ]);
    useChatArtifactsStore.setState({ artifactsByChat: {} });
  });

  it("resolves Windows backslash and absolute drive inline file paths and routes them to Editor", async () => {
    const resolve = vi
      .spyOn(acpDesktop, "resolveChatFileReference")
      .mockImplementation(async (_projectId, dest) => {
        if (dest === "src/app/store.ts:18") {
          return {
            resource: {
              rootId: "root-inline",
              relativePath: "src/app/store.ts",
            },
            lineNumber: 18,
          };
        }
        if (dest === "D:\\Sage\\package.json") {
          return {
            resource: {
              rootId: "root-inline",
              relativePath: "package.json",
            },
            lineNumber: null,
          };
        }
        return null;
      });

    render(
      <ChatMarkdown
        text={
          "Check `src\\app\\store.ts:18`, `D:\\Sage\\package.json`, and `\\\\server\\share\\secret.txt`."
        }
        fileReferenceOwner={owner}
      />,
    );

    const relChip = await screen.findByRole("button", {
      name: "Open src/app/store.ts",
    });
    const absChip = await screen.findByRole("button", {
      name: "Open package.json",
    });
    expect(resolve).not.toHaveBeenCalledWith(
      "project-inline",
      "\\\\server\\share\\secret.txt",
    );

    fireEvent.click(relChip);
    await waitFor(() =>
      expect(openAgentArtifact).toHaveBeenCalledWith({
        owner,
        target: "file",
        resource: { rootId: "root-inline", relativePath: "src/app/store.ts" },
      }),
    );

    fireEvent.click(absChip);
    await waitFor(() =>
      expect(openAgentArtifact).toHaveBeenCalledWith({
        owner,
        target: "file",
        resource: { rootId: "root-inline", relativePath: "package.json" },
      }),
    );
  });
});
