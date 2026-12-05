import type { ArtifactSummary } from "../../features/artifacts/types";
import type {
  InlineFormat,
  MarkdownPreviewDocument,
} from "../../features/files/markdownPreview";
import { openAgentPaneView } from "./agentPaneViewOpen";

const BAD_INLINE_CH = /[\s?#<>*`"'=()[\]]/;

export function inlineCandidatesFor(
  formats: MarkdownPreviewDocument["formats"],
): string[] {
  const out: string[] = [];
  const visit = (spans: InlineFormat[]) => {
    for (const s of spans) {
      if (out.length >= 32) return;
      if (typeof s === "string" || "link" in s) continue;
      if (
        s.tag === "code" &&
        s.children.length === 1 &&
        typeof s.children[0] === "string"
      ) {
        const t = s.children[0];
        if (
          t.length <= 256 &&
          !out.includes(t) &&
          !BAD_INLINE_CH.test(t) &&
          !t.startsWith("\\\\") &&
          !t.startsWith("//") &&
          !t.includes("..") &&
          !t.includes("://") &&
          !t.includes("node_modules") &&
          !t.startsWith(".git") &&
          (t.includes("/") ||
            t.includes("\\") ||
            /\.[A-Za-z\d]{1,8}(?::\d+)*$/.test(t))
        )
          out.push(t);
      } else {
        visit(s.children);
      }
    }
  };
  for (const entry of formats) visit(entry.spans);
  return out;
}

export function openChatArtifactView(
  chatId: string,
  artifact: Pick<ArtifactSummary, "id" | "title">,
): void {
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

export function findMatchingChatArtifact(
  artifacts: readonly ArtifactSummary[],
  rawKey: string,
): ArtifactSummary | undefined {
  const key = rawKey.startsWith("artifact:")
    ? rawKey.slice("artifact:".length).trim()
    : rawKey.trim();
  if (!key) return undefined;
  return artifacts.find(
    (item) => item.id === key || (key.length >= 3 && item.title === key),
  );
}
