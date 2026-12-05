import {
  useEffect,
  useMemo,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";

import {
  admitHttpWebUrl,
  renderMarkdownPreview,
} from "../../files/markdownPreview";
import {
  renderMarkdownStream,
  type MarkdownStream,
} from "../../files/markdownStream";
import { markdownListMarkerWidth } from "../../files/markdownTextLocations";
import { MarkdownBlocks } from "../../files/MarkdownBlocks";
import type { ResourceRef } from "../../../domain/workbench";
import type { AgentArtifactOwner } from "../../../domain/agentArtifact";
import {
  resolveMarkdownRefs,
  type ResolvedChatFileRef,
  type ResolvedInlineRef,
} from "./ChatMarkdownFileRefCache";
import {
  agentArtifactOwnerIsCurrent,
  openAgentArtifact,
  openAgentFolderInEditor,
} from "../../../app/openAgentArtifact";
import { FileText, Folder, Globe2 } from "../../../ui/leanIcons";
import { useWorkbenchStore } from "../../../app/store";
import { openPaneBrowser } from "../../../shared/state/openPaneBrowser";
import {
  findMatchingChatArtifact,
  inlineCandidatesFor,
  openChatArtifactView,
} from "../../../shared/state/chatArtifactLinks";
import { useChatArtifacts } from "../../../shared/state/chatArtifactsStore";
import { MermaidFigureBoundary } from "./MermaidFigureBoundary";
import { ChatCodeBlock } from "./ChatCodeBlock";
import type { StreamRuns } from "./streamTail";
import type nextStreamRuns from "./streamTail";

// Loaded lazily to stay out of the first Chat; text streams undecorated until
// it is ready.
let tracker: typeof nextStreamRuns | null = null;
let loading: Promise<void> | null = null;

export const streamRunTracker = () => tracker;

export function loadStreamRuns(): Promise<void> {
  loading ??= import("./streamTail").then(
    (module) => {
      tracker = module.default;
    },
    () => {
      // A failed import is retried by the next streamed answer.
      loading = null;
    },
  );
  return loading;
}

void loadStreamRuns();

// Existing blocks are settled on remount so they do not flash.
function settleMountedStream(element: HTMLDivElement | null) {
  for (const animation of element?.getAnimations?.({ subtree: true }) ?? [])
    if ((animation as CSSAnimation).animationName === "acp-stream-in")
      animation.finish();
}

export function ChatMarkdown({
  text,
  streaming = false,
  fileReferenceOwner,
}: {
  text: string;
  streaming?: boolean;
  fileReferenceOwner?: AgentArtifactOwner;
}) {
  const [parsed, setParsed] = useState<MarkdownStream & { input: string }>(
    () => ({
      input: text,
      ...(streaming
        ? renderMarkdownStream(text)
        : { source: text, document: renderMarkdownPreview(text) }),
    }),
  );
  let current = parsed;
  if (parsed.input !== text) {
    current = {
      input: text,
      ...(streaming
        ? renderMarkdownStream(text, parsed)
        : { source: text, document: renderMarkdownPreview(text) }),
    };
    setParsed(current);
  }
  const document = current.document;
  // Appended spans are retained so older fades finish while new words trail.
  const [stream, setStream] = useState<{
    text: string;
    document: typeof document;
    runs?: StreamRuns | null;
  }>(() => ({ text, document }));
  const trackRuns = streaming ? streamRunTracker() : null;
  if (stream.text !== text)
    setStream({
      text,
      document,
      runs: trackRuns?.(stream.runs, stream.document, document),
    });
  const streamRuns = streaming && stream.text === text ? stream.runs : null;
  useEffect(() => {
    if (streaming) void loadStreamRuns();
  }, [streaming]);
  const listMarkerWidth = useMemo(
    () => markdownListMarkerWidth(document.blocks),
    [document],
  );
  const ownerKey = fileReferenceOwner
    ? JSON.stringify([
        fileReferenceOwner.projectId,
        fileReferenceOwner.chatId,
        fileReferenceOwner.sessionId,
      ])
    : null;
  const chatArtifacts = useChatArtifacts(fileReferenceOwner?.chatId);
  const projectId = fileReferenceOwner?.projectId;
  const inlineCandidates = useMemo(
    () => inlineCandidatesFor(document.formats),
    [document],
  );
  const [resolvedLinks, setResolvedLinks] = useState<{
    document: typeof document;
    ownerKey: string;
    links: (ResolvedChatFileRef | null)[];
    inlineRefs: ReadonlyMap<string, ResolvedInlineRef>;
  } | null>(null);
  useEffect(() => {
    let current = true;
    if (streaming || !ownerKey || !projectId) {
      return () => {
        current = false;
      };
    }
    void resolveMarkdownRefs(
      projectId,
      document.fileLinks,
      inlineCandidates,
    ).then(({ links, inlineRefs }) => {
      if (current) setResolvedLinks({ document, ownerKey, links, inlineRefs });
    });
    return () => {
      current = false;
    };
  }, [document, inlineCandidates, ownerKey, projectId, streaming]);
  const fileLinks =
    resolvedLinks?.document === document && resolvedLinks.ownerKey === ownerKey
      ? resolvedLinks.links
      : [];
  const inlineRefs =
    resolvedLinks?.document === document && resolvedLinks.ownerKey === ownerKey
      ? resolvedLinks.inlineRefs
      : null;
  const openFileRef = (resource: ResourceRef, lineNumber: number | null) => {
    if (!fileReferenceOwner) return;
    void (async () => {
      const opened = await openAgentArtifact({
        owner: fileReferenceOwner,
        target: "file",
        resource,
      });
      if (!opened || lineNumber === null) return;
      const workbench = useWorkbenchStore.getState();
      if (
        !agentArtifactOwnerIsCurrent(
          fileReferenceOwner,
          workbench.projectGeneration,
        )
      )
        return;
      await workbench.openFileLocation({
        projectId: fileReferenceOwner.projectId,
        transitionEpoch: workbench.nativeTransitionEpoch,
        resource,
        lineNumber,
        columnNumber: 1,
        selection: { kind: "caret" },
      });
    })();
  };
  const chatId = fileReferenceOwner?.chatId;
  const renderLink = (index: number) => {
    const rawLink = document.fileLinks[index];
    const linkAction = (label: string, onClick: () => void) => (
      <button
        type="button"
        className="acp-resource-action"
        aria-label={label}
        onClick={onClick}
      >
        {rawLink.label}
      </button>
    );
    if (rawLink?.destination.startsWith("artifact:") && chatId) {
      const target = findMatchingChatArtifact(
        chatArtifacts,
        rawLink.destination,
      );
      if (target)
        return linkAction(`Open artifact ${target.title}`, () =>
          openChatArtifactView(chatId, target),
        );
    }
    const link = fileLinks[index];
    return link
      ? linkAction(`Open ${link.resource.relativePath}`, () =>
          openFileRef(link.resource, link.lineNumber),
        )
      : rawLink.label;
  };
  const renderWebLink = (href: string, children: ReactNode): ReactNode => {
    const url = admitHttpWebUrl(href);
    return url ? (
      <button
        type="button"
        className="markdown-web-link markdown-web-link--interactive"
        title={url}
        onClick={() => openPaneBrowser(url, chatId)}
      >
        {children}
      </button>
    ) : (
      <span className="markdown-web-link" title={href}>
        {children}
      </span>
    );
  };
  const renderInlineCode = (raw: string) => {
    const inlineChip = (
      kind: "artifact" | "file" | "folder" | "web",
      label: string,
      onClick: () => void,
      title?: string,
    ) => {
      const Icon =
        kind === "folder" ? Folder : kind === "web" ? Globe2 : FileText;
      return (
        <button
          type="button"
          className={`acp-inline-ref acp-inline-ref--${kind}`}
          aria-label={label}
          title={title}
          onClick={onClick}
        >
          <Icon size={12} aria-hidden="true" />
          <code>{raw}</code>
        </button>
      );
    };
    const webUrl = admitHttpWebUrl(raw);
    if (webUrl) {
      return inlineChip(
        "web",
        `Open ${webUrl} in browser`,
        () => openPaneBrowser(webUrl, chatId),
        webUrl,
      );
    }
    const ref = inlineRefs?.get(raw);
    if (!ref && chatId) {
      const artifactMatch = findMatchingChatArtifact(chatArtifacts, raw);
      if (artifactMatch)
        return inlineChip(
          "artifact",
          `Open artifact ${artifactMatch.title}`,
          () => openChatArtifactView(chatId, artifactMatch),
        );
    }
    if (!ref) return null;
    const isFolder = ref.kind === "folder";
    return inlineChip(
      ref.kind,
      `Open ${isFolder ? "folder " : ""}${ref.resource.relativePath}`,
      () =>
        isFolder
          ? fileReferenceOwner &&
            openAgentFolderInEditor(fileReferenceOwner, ref.resource)
          : openFileRef(ref.resource, ref.lineNumber),
    );
  };
  return (
    <div
      ref={settleMountedStream}
      className="acp-markdown"
      style={
        { "--chat-list-marker-width": `${listMarkerWidth}ch` } as CSSProperties
      }
    >
      <MarkdownBlocks
        document={document}
        streamRuns={streamRuns}
        renderLink={renderLink}
        renderWebLink={renderWebLink}
        renderInlineCode={renderInlineCode}
        renderCode={(block) => {
          const isMermaid = block.language.toLowerCase() === "mermaid";
          const streamingMermaid = isMermaid && streaming && !block.fenceClosed;
          return isMermaid && !streamingMermaid ? (
            <MermaidFigureBoundary source={block.text} card />
          ) : (
            <ChatCodeBlock
              language={block.language}
              source={block.text}
              streaming={streamingMermaid}
            />
          );
        }}
      />
      {document.sourceLimitExceeded || document.truncated ? (
        <p>Chat preview truncated</p>
      ) : null}
    </div>
  );
}
