import type { ReactNode } from "react";
import { AlertTriangle, Info, ShieldCheck, Sparkles } from "../../ui/leanIcons";
import { openPaneBrowser } from "../../workbench/AgentArtifactPaneControls";
import {
  admitHttpWebUrl,
  type MarkdownPreviewBlock,
} from "../files/markdownPreview";
import { resolveAlertBlock, type AlertKind } from "./artifactAnchor";

export const ALERT_ICONS: Record<AlertKind, typeof Info> = {
  note: Info,
  tip: Sparkles,
  important: ShieldCheck,
  warning: AlertTriangle,
  caution: AlertTriangle,
};

export function renderArtifactWebLink(
  href: string,
  children: ReactNode,
): ReactNode {
  const url = admitHttpWebUrl(href);
  return url ? (
    <button
      type="button"
      className="markdown-web-link markdown-web-link--interactive"
      title={url}
      onClick={() => openPaneBrowser(url)}
    >
      {children}
    </button>
  ) : (
    <span className="markdown-web-link" title={href}>
      {children}
    </span>
  );
}

export function partitionMarkdownSections(
  blocks: readonly MarkdownPreviewBlock[],
) {
  const out: {
    key: string;
    alert: ReturnType<typeof resolveAlertBlock>;
    alertIndex: number;
    blocks: MarkdownPreviewBlock[];
    indices: number[];
  }[] = [];
  let batchBlocks: MarkdownPreviewBlock[] = [];
  let batchIndices: number[] = [];

  const flush = () => {
    if (batchBlocks.length === 0) return;
    out.push({
      key: `slice-${batchIndices[0]}`,
      alert: null,
      alertIndex: -1,
      blocks: batchBlocks,
      indices: batchIndices,
    });
    batchBlocks = [];
    batchIndices = [];
  };

  blocks.forEach((block, index) => {
    const alert = resolveAlertBlock(block);
    if (alert) {
      flush();
      out.push({
        key: `alert-${index}`,
        alert,
        alertIndex: index,
        blocks: [],
        indices: [index],
      });
    } else {
      batchBlocks.push(block);
      batchIndices.push(index);
    }
  });
  flush();
  return out;
}
