import type { AgentArtifactOwner } from "../../../../domain/agentArtifact";
import {
  LazyModuleBoundary,
  preloadLazyModule,
} from "../../../../ui/LazyModuleBoundary";

const loadMarkdown = () =>
  import("./ChatMarkdown").then(({ ChatMarkdown }) => ({
    default: ChatMarkdown,
  }));

export function preloadMarkdown(): void {
  preloadLazyModule(loadMarkdown);
}

export function renderMarkdown(
  text: string,
  streaming = false,
  fileReferenceOwner?: AgentArtifactOwner,
) {
  return (
    <LazyModuleBoundary
      label="Markdown renderer"
      load={loadMarkdown}
      fallback={<p>{text}</p>}
      render={(ChatMarkdown) => (
        <ChatMarkdown
          text={text}
          streaming={streaming}
          fileReferenceOwner={fileReferenceOwner}
        />
      )}
    />
  );
}
