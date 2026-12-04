import { SageMark } from "../../ui/leanIconCore";
import { NoticePart } from "./lazyParts";
import { ProjectScopeChip } from "./LazyProjectScopeChip";
import "./chat-home.css";

export function ChatHome({
  projectName,
  ...suggestions
}: {
  projectName?: string | null;
  harnessName?: string | null;
  modelId?: string | null;
  onSelectStarter?: (prompt: string) => void;
}) {
  return (
    <section className="chat-home" aria-label="New chat">
      <SageMark />
      <h3>What should we work on?</h3>
      <div className="chat-home__meta">
        {projectName ? (
          <ProjectScopeChip projectName={projectName} variant="caption" />
        ) : null}
        <NoticePart part="ChatHomeSuggestions" {...suggestions} />
      </div>
    </section>
  );
}
