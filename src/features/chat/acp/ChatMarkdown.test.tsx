import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ChatMarkdown } from "./ChatMarkdown";
import {
  MAX_MARKDOWN_PREVIEW_BLOCKS,
  renderMarkdownPreview,
} from "../../files/markdownPreview";
import * as markdownPreview from "../../files/markdownPreview";
import { resetBrowserDesktopForTests } from "../../../../tests/ui/simulator/browserDesktop";
import {
  browserRef,
  browserSnapshot,
} from "../../../../tests/ui/simulator/browserWorkspaceFixture";
import {
  acpProjectionStoreFor,
  clearAcpProjectionRegistry,
} from "../../../app/acpProjectionRegistry";
import { useWorkbenchStore } from "../../../app/store";
import type {
  AcpChatPage,
  ProjectGeneration,
  SageChatId,
  SageProjectId,
} from "../../../domain/acp";
import type { AgentArtifactOwner } from "../../../domain/agentArtifact";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { fakeNativeForTest } from "../../../test/fakeNative";

const initialWorkbench = useWorkbenchStore.getState();
const readme = browserRef("README.md");
const owner = {
  projectId: browserSnapshot.project!.id,
  chatId: browserSnapshot.activeTabId!,
  sessionId: "session-a",
} as AgentArtifactOwner;

/** The chat that owns the answer is current in its open project. */
function seedOwnerChat(sessionId: string = owner.sessionId) {
  const scope = {
    projectId: owner.projectId as SageProjectId,
    projectGeneration: String(
      useWorkbenchStore.getState().projectGeneration,
    ) as ProjectGeneration,
    chatId: owner.chatId as SageChatId,
  };
  const store = acpProjectionStoreFor(owner.chatId).getState();
  store.activateScope(scope);
  store.applyAuthoritativePage(scope, {
    projectId: owner.projectId,
    chatId: owner.chatId,
    title: "Chat",
    projectionRevision: sessionId === owner.sessionId ? "1" : "2",
    currentSessionId: sessionId,
    sessions: [],
    turns: [],
    nextCursor: null,
  } as unknown as AcpChatPage);
}

/** Rust resolves README.md links in the answer to a line of the project file. */
async function resolvingReadme(lineNumber: number | null) {
  const native = fakeNativeForTest();
  native.handle("resolve_chat_file_reference", () => ({
    resource: readme,
    lineNumber,
  }));
  resetBrowserDesktopForTests();
  await useWorkbenchStore.getState().initialize();
  seedOwnerChat();
  return native;
}

const openReadmeTab = () =>
  useWorkbenchStore
    .getState()
    .tabs.find((tab) => tab.resource?.relativePath === "README.md");

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  clearAcpProjectionRegistry();
  useWorkbenchStore.setState(initialWorkbench, true);
  resetBrowserDesktopForTests();
});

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
      await import("../../files/FileMarkdownPreview");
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
      await import("../../files/FileMarkdownPreview");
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
      await import("../../files/FileMarkdownPreview");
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
      await import("../../files/FileMarkdownPreview");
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

  it("opens nothing for an answer whose chat has moved to another session (denied admission)", async () => {
    const native = await resolvingReadme(12);
    seedOwnerChat("session-later");
    render(
      <ChatMarkdown
        text="**[readme](README.md:12)**"
        fileReferenceOwner={owner}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "Open README.md" }),
    );
    expect(native.argsOf("resolve_chat_file_reference")).toHaveLength(1);
    await act(async () => undefined);
    expect(openReadmeTab()).toBeUndefined();
    expect(useWorkbenchStore.getState().fileNavigationTarget).toBeNull();
  });

  it("does not jump to a line when the chat moves on while the file opens (stale admission)", async () => {
    await resolvingReadme(12);
    const editor = getWorkbenchPorts().editor;
    const open = editor.openEditorDocument.bind(editor);
    // The chat starts a new session while the file is being read.
    vi.spyOn(editor, "openEditorDocument").mockImplementationOnce(
      async (resource) => {
        seedOwnerChat("session-later");
        return open(resource);
      },
    );
    render(
      <ChatMarkdown
        text="**[readme](README.md:12)**"
        fileReferenceOwner={owner}
      />,
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "Open README.md" }),
    );
    await waitFor(() => expect(openReadmeTab()).toBeDefined());
    await act(async () => undefined);
    expect(useWorkbenchStore.getState().fileNavigationTarget).toBeNull();
  });
  it("preserves adjacent literal inline code in Chat and Editor", async () => {
    const { FileMarkdownPreview } =
      await import("../../files/FileMarkdownPreview");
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
      await import("../../files/FileMarkdownPreview");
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
    await resolvingReadme(7);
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
    const native = await resolvingReadme(12);
    render(
      <ChatMarkdown
        text="See [README.md](README.md:12)"
        fileReferenceOwner={owner}
      />,
    );

    fireEvent.click(
      await screen.findByRole("button", { name: "Open README.md" }),
    );
    expect(native.argsOf("resolve_chat_file_reference")).toEqual([
      { request: { projectId: owner.projectId, destination: "README.md:12" } },
    ]);
    await waitFor(() =>
      expect(useWorkbenchStore.getState().fileNavigationTarget).toMatchObject({
        resource: readme,
        lineNumber: 12,
        columnNumber: 1,
      }),
    );
    expect(useWorkbenchStore.getState().activeTabId).toBe(openReadmeTab()?.id);
  });
  it("keeps a repeated plain label inert before the inline link", async () => {
    await resolvingReadme(null);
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

  it("does not duplicate the answer copy action below a rendered diagram", async () => {
    render(<ChatMarkdown text={"```mermaid\ngraph TD\nA --> B\n```"} />);
    await screen.findByRole("img", { name: "Mermaid diagram" });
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
