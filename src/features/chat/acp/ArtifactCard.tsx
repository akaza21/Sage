import {
  ArrowRight,
  FileText,
  Globe2,
  MessageSquare,
} from "../../../ui/leanIcons";
import { SquareArrowOutUpRight, Workflow } from "../../../ui/leanIconNodesLazy";
import { openAgentPaneView } from "../../../workbench/agentPaneViewOpen";
import { submitPromptToChat } from "../../artifacts/artifactActions";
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

  return (
    <article
      className="acp-artifact-card"
      aria-label={`Artifact ${artifact.title}`}
      data-artifact-id={artifact.id}
      data-artifact-kind={artifact.kind}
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
            {artifact.unresolvedAnnotationCount > 0 ? (
              <span className="acp-artifact-card__comments">
                <MessageSquare size={11} aria-hidden="true" />
                {artifact.unresolvedAnnotationCount}
              </span>
            ) : null}
          </span>
          {artifact.summary ? (
            <span className="acp-artifact-card__summary">
              {artifact.summary}
            </span>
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
