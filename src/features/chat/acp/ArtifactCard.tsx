import { useEffect, useState } from "react";
import {
  ArrowRight,
  FileText,
  Globe2,
  MessageSquare,
} from "../../../ui/leanIcons";
import { SquareArrowOutUpRight, Workflow } from "../../../ui/leanIconNodesLazy";
import { openAgentPaneView } from "../../../shared/state/agentPaneViewOpen";
import { submitPromptToChat } from "../../artifacts/artifactActions";
import type {
  ArtifactLiveQueryDetail,
  ArtifactLiveState,
} from "../../artifacts/artifactLiveTypes";
import type { ArtifactKind, ArtifactSummary } from "../../artifacts/types";
import "./artifact-card.css";

const KIND_META: Record<
  ArtifactKind,
  { label: string; Icon: typeof FileText }
> = {
  markdown: { label: "Document", Icon: FileText },
  diagram: { label: "Diagram", Icon: Workflow },
  html: { label: "HTML", Icon: Globe2 },
};

const LIVE_EVENT = "sage:artifact-live";
const LIVE_QUERY_EVENT = "sage:artifact-live-query";

function useCardLiveState(
  chatId: string,
  artifactId: string,
): ArtifactLiveState | null {
  const [live, setLive] = useState<ArtifactLiveState | null>(() => {
    if (typeof window === "undefined") return null;
    const detail: ArtifactLiveQueryDetail = {
      chatId,
      artifactId,
      snapshot: null,
    };
    window.dispatchEvent(new CustomEvent(LIVE_QUERY_EVENT, { detail }));
    return detail.snapshot;
  });

  useEffect(() => {
    const onLive = (event: Event) => {
      const detail = (event as CustomEvent<ArtifactLiveState>).detail;
      if (
        !detail ||
        detail.chatId !== chatId ||
        detail.artifactId !== artifactId
      ) {
        return;
      }
      setLive(detail.streaming ? detail : null);
    };
    window.addEventListener(LIVE_EVENT, onLive);
    return () => window.removeEventListener(LIVE_EVENT, onLive);
  }, [artifactId, chatId]);

  return live;
}

export function ArtifactCard({
  chatId,
  artifact,
  interactive = true,
}: {
  chatId: string;
  artifact: ArtifactSummary;
  interactive?: boolean;
}) {
  const { label, Icon } = KIND_META[artifact.kind];
  const live = useCardLiveState(chatId, artifact.id);
  const writing = Boolean(live?.streaming);

  const openArtifact = () => {
    openAgentPaneView(
      {
        chatId,
        kind: "artifact",
        title: artifact.title,
        source: artifact.id,
      },
      artifact.id,
    );
  };

  const handleProceed = () => {
    void submitPromptToChat(
      chatId,
      `Proceed with "${artifact.title}" (v${artifact.version}).`,
    );
  };

  const subtitle = writing
    ? `Sage Artifact · ${live?.harnessLabel ? `${live.harnessLabel} writing…` : "Writing…"}`
    : artifact.summary || `Sage Artifact · v${artifact.version}`;

  return (
    <article
      className={`acp-artifact-card${writing ? " acp-artifact-card--writing" : ""}`}
      aria-label={`Artifact ${artifact.title}`}
      data-artifact-id={artifact.id}
      data-artifact-kind={artifact.kind}
      data-artifact-writing={writing ? "true" : undefined}
    >
      <button
        type="button"
        className="acp-artifact-card__main"
        onClick={openArtifact}
      >
        <span className="acp-artifact-card__icon" aria-hidden="true">
          <Icon size={16} />
        </span>
        <span className="acp-artifact-card__copy">
          <span className="acp-artifact-card__title-row">
            <span className="acp-artifact-card__title">{artifact.title}</span>
            <span className="acp-artifact-card__badge">{label}</span>
            <span className="acp-artifact-card__version">
              v{artifact.version}
            </span>
            {writing ? (
              <span
                className="acp-artifact-card__live"
                role="status"
                aria-live="polite"
              >
                <span className="acp-artifact-card__dot" aria-hidden="true" />
                Writing…
              </span>
            ) : null}
            {artifact.unresolvedAnnotationCount > 0 ? (
              <span className="acp-artifact-card__comments">
                <MessageSquare size={11} aria-hidden="true" />
                {artifact.unresolvedAnnotationCount}
              </span>
            ) : null}
          </span>
          {subtitle ? (
            <span className="acp-artifact-card__summary">{subtitle}</span>
          ) : null}
        </span>
      </button>

      <div className="acp-artifact-card__actions">
        <button
          type="button"
          className="acp-artifact-card__btn"
          title="Open in side pane"
          onClick={openArtifact}
        >
          Open
          <SquareArrowOutUpRight size={11} aria-hidden="true" />
        </button>
        {artifact.actionable && interactive ? (
          <button
            type="button"
            className="acp-artifact-card__btn acp-artifact-card__btn--primary"
            onClick={handleProceed}
          >
            Proceed
            <ArrowRight size={12} aria-hidden="true" />
          </button>
        ) : null}
      </div>
    </article>
  );
}

export function ArtifactCards({
  chatId,
  artifacts,
  interactive = true,
}: {
  chatId: string;
  artifacts: readonly ArtifactSummary[];
  interactive?: boolean;
}) {
  if (artifacts.length === 0) return null;
  return (
    <div className="acp-artifact-cards" aria-label="Chat artifacts">
      {artifacts.map((artifact) => (
        <ArtifactCard
          key={artifact.id}
          chatId={chatId}
          artifact={artifact}
          interactive={interactive}
        />
      ))}
    </div>
  );
}
