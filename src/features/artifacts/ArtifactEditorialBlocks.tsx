import type { ReactNode } from "react";
import { MarkdownBlocks } from "../files/MarkdownBlocks";
import type {
  MarkdownPreviewBlock,
  MarkdownPreviewDocument,
} from "../files/markdownPreview";
import {
  resolveAlertBlock,
  sliceAlertDocument,
  sliceMarkdownDocument,
} from "./artifactAnchor";
import {
  isPlaceholderLine,
  normalizeHarnessTone,
} from "./artifactEditorialHelpers";
import { ALERT_ICONS, renderArtifactWebLink } from "./artifactMarkdownHelpers";

export function ArtifactLiveCaret({
  harnessLabel,
  streaming,
}: {
  harnessLabel: string;
  streaming: boolean;
}) {
  const tone = normalizeHarnessTone(harnessLabel);
  return (
    <span
      className="artifact-live-caret"
      data-harness={tone}
      data-streaming={streaming ? "true" : "false"}
      role="status"
      aria-live="polite"
      aria-label={
        streaming ? `${harnessLabel} is writing` : `${harnessLabel} updated`
      }
    >
      <span className="artifact-live-caret__pill">{harnessLabel}</span>
      <span className="artifact-live-caret__bar" aria-hidden="true" />
    </span>
  );
}

export function ArtifactEditorialBlocks({
  parsedDoc,
  activeBlockIndex,
  activeKey,
  harnessLabel,
  streaming,
  renderLink,
  renderMarkdownCode,
}: {
  parsedDoc: MarkdownPreviewDocument;
  activeBlockIndex: number | null;
  activeKey: string;
  harnessLabel: string | null;
  streaming: boolean;
  renderLink: (index: number) => ReactNode;
  renderMarkdownCode: (
    block: Extract<MarkdownPreviewBlock, { kind: "code" }>,
  ) => ReactNode;
}) {
  return (
    <>
      {parsedDoc.blocks.map((block, index) => {
        const alert = resolveAlertBlock(block);
        const isActive = activeBlockIndex === index && Boolean(harnessLabel);
        const headingId =
          block.kind === "heading" ? `artifact-heading-${index}` : undefined;
        const placeholder =
          block.kind === "paragraph" && isPlaceholderLine(block.text);

        if (alert) {
          const Icon = ALERT_ICONS[alert.kind];
          const alertDoc = sliceAlertDocument(parsedDoc, index, alert);
          return (
            <div
              key={isActive ? `alert-${index}-${activeKey}` : `alert-${index}`}
              className={`artifact-editorial__block${isActive ? " artifact-editorial__block--active" : ""}`}
              data-active-live-block={isActive ? "true" : undefined}
            >
              <aside
                className={`artifact-alert artifact-alert--${alert.kind}`}
                aria-label={alert.label}
              >
                <div className="artifact-alert__title">
                  <Icon size={14} aria-hidden="true" />
                  <span>{alert.label}</span>
                </div>
                <MarkdownBlocks
                  document={alertDoc}
                  renderLink={renderLink}
                  renderWebLink={renderArtifactWebLink}
                  renderCode={renderMarkdownCode}
                />
              </aside>
              {isActive && harnessLabel ? (
                <ArtifactLiveCaret
                  harnessLabel={harnessLabel}
                  streaming={streaming}
                />
              ) : null}
            </div>
          );
        }

        const subDoc = sliceMarkdownDocument(parsedDoc, [block], [index]);
        return (
          <div
            key={isActive ? `block-${index}-${activeKey}` : `block-${index}`}
            id={headingId}
            data-artifact-heading-id={headingId}
            data-active-live-block={isActive ? "true" : undefined}
            className={`artifact-editorial__block${placeholder ? " artifact-editorial__placeholder" : ""}${isActive ? " artifact-editorial__block--active" : ""}`}
          >
            <MarkdownBlocks
              document={subDoc}
              renderLink={renderLink}
              renderWebLink={renderArtifactWebLink}
              renderCode={renderMarkdownCode}
            />
            {isActive && harnessLabel ? (
              <ArtifactLiveCaret
                harnessLabel={harnessLabel}
                streaming={streaming}
              />
            ) : null}
          </div>
        );
      })}
    </>
  );
}
