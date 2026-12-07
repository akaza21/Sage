import { useId } from "react";

import type { AcpItem } from "../../../../domain/acp";

type UnknownProjectionItem = Extract<AcpItem, { kind: "unsupported" }>;

export function UnknownItem({
  item: { lifecycle, payload },
}: {
  item: UnknownProjectionItem;
}) {
  const descriptionId = useId();
  const dialogNotice = payload.category === "pi_dialog_cancelled";
  if (dialogNotice && lifecycle === "cancelled") {
    return (
      <p
        className="acp-unknown acp-lifecycle-notice"
        data-activity-kind="unknown"
        data-activity-state="cancelled"
        role="status"
      >
        {payload.summary}
      </p>
    );
  }
  return (
    <article
      className="acp-activity acp-activity-card acp-unknown"
      role="group"
      aria-label="Unsupported tool activity"
      aria-describedby={descriptionId}
      data-activity-kind="unknown"
      data-activity-state="unsupported"
    >
      <span className="sr-only" id={descriptionId}>
        This harness activity is not supported by Sage
      </span>
      <header>
        <strong>
          {(dialogNotice && payload.summary) || "Unsupported activity"}
        </strong>
        <span
          className="acp-state"
          role="status"
          aria-label="Unsupported"
          aria-live="off"
        >
          Unsupported
        </span>
      </header>
      <details className="acp-details">
        <summary>Activity details</summary>
        {!dialogNotice && <p>{payload.summary}</p>}
        <span className="acp-unknown__category">{payload.category}</span>
        {payload.truncated && <span>Summary truncated</span>}
      </details>
    </article>
  );
}
