import { useEffect } from "react";
import { FileText } from "../../ui/leanIcons";
import { Globe, Workflow } from "../../ui/leanIconNodesLazy";

import { openAgentPaneView } from "../../shared/state/agentPaneViewOpen";
import { useChatArtifacts } from "../../shared/state/chatArtifactsStore";
import type { ArtifactKind, ArtifactSummary } from "./types";

const KIND_LABEL: Record<ArtifactKind, string> = {
  markdown: "Doc",
  diagram: "Diagram",
  html: "HTML",
};

function kindIcon(kind: ArtifactKind) {
  if (kind === "html") return <Globe size={15} aria-hidden="true" />;
  if (kind === "diagram") return <Workflow size={15} aria-hidden="true" />;
  return <FileText size={15} aria-hidden="true" />;
}

function openItem(chatId: string, artifact: ArtifactSummary) {
  openAgentPaneView(
    {
      chatId,
      kind: "artifact",
      title: artifact.title,
      source: artifact.id,
    },
    artifact.id,
  );
}

/** Right-pane directory of all docs, diagrams, and HTML artifacts in a chat. */
export function ArtifactsListView({
  projectId,
  chatId,
}: {
  projectId: string | null;
  chatId: string;
}) {
  const artifacts = useChatArtifacts(chatId);
  useEffect(() => {
    if (!projectId || !chatId) return;
    void import("./artifactSync").then(({ syncArtifactsForChat }) =>
      syncArtifactsForChat(projectId, chatId),
    );
  }, [projectId, chatId]);

  return (
    <div className="artifact-surface artifact-surface--list">
      <header className="artifact-surface__header">
        <div className="artifact-surface__identity">
          <h2 className="artifact-surface__title">Artifacts</h2>
          <span className="artifact-surface__badge">{artifacts.length}</span>
        </div>
      </header>
      <div className="artifact-surface__body">
        {artifacts.length === 0 ? (
          <p className="artifact-surface__empty">
            Docs, plans, Mermaid diagrams, and HTML previews created in this
            chat appear here.
          </p>
        ) : (
          <ul className="artifact-list" aria-label="Chat artifacts">
            {artifacts.map((item) => (
              <li key={item.id}>
                <button
                  type="button"
                  className="artifact-list__row"
                  onClick={() => openItem(chatId, item)}
                >
                  <span className="artifact-list__icon">
                    {kindIcon(item.kind)}
                  </span>
                  <span className="artifact-list__meta">
                    <span className="artifact-list__title">{item.title}</span>
                    {item.summary ? (
                      <span className="artifact-list__summary">
                        {item.summary}
                      </span>
                    ) : null}
                  </span>
                  <span className="artifact-surface__badge">
                    {KIND_LABEL[item.kind]}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}
