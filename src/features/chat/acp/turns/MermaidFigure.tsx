import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import { pinnedAgentChatOwner } from "../../../../shared/state/agentChatOwner";
import { ChevronRight, Copy } from "../../../../ui/leanIcons";
import { Workflow } from "../../../../ui/leanIconNodesLazy";
import { openAgentPaneView } from "../../../../shared/state/agentPaneViewOpen";
import { featureLoaders } from "../../../../shared/state/featureAdapters";
import { diagramKindMeta, mermaidAccessibility } from "./mermaidAccessibility";

const UNSAFE_DIAGRAM_SOURCE_RE = /<\s*script\b|javascript:/iu;

function sourceKey(source: string) {
  let hash = 5381;
  for (let index = 0; index < source.length; index += 1)
    hash = (hash * 33) ^ source.charCodeAt(index);
  return `${(hash >>> 0).toString(36)}:${source.length}`;
}

export function MermaidFigure({
  source,
  copySource = true,
}: {
  source: string;
  copySource?: boolean;
}) {
  const figureId = useId();
  const accessible = useMemo(() => mermaidAccessibility(source), [source]);
  const identity = useMemo(() => ({ source }), [source]);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [renderState, setRenderState] = useState<{
    identity: typeof identity;
    status: "loading" | "ready" | "error";
    width: number;
  }>({ identity, status: "loading", width: 320 });
  const [copyState, setCopyState] = useState<{
    identity: typeof identity;
    status: string;
  } | null>(null);
  const status = copyState?.identity === identity ? copyState.status : "";

  const sourceInvalid = !source.trim() || UNSAFE_DIAGRAM_SOURCE_RE.test(source);

  useEffect(() => {
    let active = true;
    const host = hostRef.current;
    if (host) host.replaceChildren();
    if (sourceInvalid) {
      return () => {
        active = false;
      };
    }
    void featureLoaders
      .mermaid()
      .then(({ renderMermaidToSvg }) => renderMermaidToSvg(source))
      .then((sanitized) => {
        if (!active) return;
        const container = hostRef.current;
        if (!container) return;
        const imported = document.importNode(sanitized.svg, true);
        imported.setAttribute("role", "img");
        imported.setAttribute("aria-label", accessible.svgLabel);
        if (accessible.description) {
          imported.setAttribute("aria-description", accessible.description);
        }
        (imported.style as CSSProperties & CSSStyleDeclaration).setProperty(
          "--mermaid-width",
          `${sanitized.width}px`,
        );
        container.replaceChildren(imported);
        setRenderState({ identity, status: "ready", width: sanitized.width });
      })
      .catch(() => {
        if (!active) return;
        hostRef.current?.replaceChildren();
        setRenderState({ identity, status: "error", width: 320 });
      });
    return () => {
      active = false;
    };
  }, [
    accessible.description,
    accessible.svgLabel,
    identity,
    source,
    sourceInvalid,
  ]);

  const currentState = sourceInvalid
    ? "error"
    : renderState.identity === identity
      ? renderState.status
      : "loading";

  return (
    <div className="acp-mermaid-container">
      <figure aria-label={`${accessible.name} (figure ${figureId})`}>
        <div
          className="acp-mermaid"
          role="region"
          aria-label={`${accessible.name} (figure ${figureId}) scroll area`}
          // No tabIndex: the WebView makes an overflowing scroller a keyboard
          // stop by itself, so a diagram that fits never adds a Tab stop.
        >
          <div ref={hostRef} />
          {currentState === "loading" ? (
            <p role="status" className="acp-mermaid__fallback">
              Rendering diagram…
            </p>
          ) : currentState === "error" ? (
            <p className="acp-mermaid__fallback">
              Diagram source is kept for copy; this mermaid diagram could not be
              drawn.
            </p>
          ) : null}
        </div>
      </figure>
      {copySource || currentState === "error" ? (
        <button
          type="button"
          className="icon-button acp-mermaid__copy"
          aria-label="Copy diagram source"
          title="Copy diagram source"
          onClick={async () => {
            setCopyState({ identity, status: "" });
            let copyMessage = "Copied";
            try {
              await navigator.clipboard.writeText(source);
            } catch {
              copyMessage = "Copy failed";
            }
            setCopyState((current) =>
              current?.identity === identity
                ? { identity, status: copyMessage }
                : current,
            );
          }}
        >
          <Copy aria-hidden="true" />
        </button>
      ) : null}
      <span role="status">{status}</span>
    </div>
  );
}

/** In a Chat message a diagram is a compact card; it opens in the right pane. */
function ChatDiagramCard({ source }: { source: string }) {
  const title = diagramKindMeta(source).label;
  return (
    <button
      className="acp-diagram-card"
      type="button"
      aria-label={`Open ${title} in the side pane`}
      onClick={(event) => {
        // The message's own Chat, else the Chat the Agent body focuses.
        const chatId =
          event.currentTarget.closest<HTMLElement>("[data-chat-id]")?.dataset
            .chatId ?? pinnedAgentChatOwner();
        if (chatId)
          openAgentPaneView(
            { chatId, kind: "diagram", title, source },
            sourceKey(source),
          );
      }}
    >
      <Workflow size={16} aria-hidden="true" />
      <span>{title}</span>
      <ChevronRight size={14} aria-hidden="true" />
    </button>
  );
}

/** In a Chat message a diagram is a card that opens it in the side pane. */
export default function MermaidEntry({
  card,
  ...props
}: {
  source: string;
  copySource?: boolean;
  card?: boolean;
}) {
  return card ? (
    <ChatDiagramCard source={props.source} />
  ) : (
    <MermaidFigure {...props} />
  );
}
