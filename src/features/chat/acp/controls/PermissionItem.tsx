import { useContext } from "react";
import { ShieldCheck } from "../../../../ui/leanIcons";

import type { AcpItem } from "../../../../domain/acp";
import { AnsweredQuestions, asksQuestions } from "./AnsweredQuestions";
import {
  awaitingPermission,
  getPermissionStatus,
} from "../turns/statusSemantics";
import { WorkedTurnTerminal } from "../activity/WorkedRows";

type PermissionProjectionItem = Extract<AcpItem, { kind: "permissionRequest" }>;

export function PermissionItem({ item }: { item: PermissionProjectionItem }) {
  const turnEnded = useContext(WorkedTurnTerminal);
  const openRequest = awaitingPermission(item as AcpItem);
  if (openRequest && !turnEnded) return null;
  if (asksQuestions(item))
    return <AnsweredQuestions item={item} unanswered={openRequest} />;
  const status = openRequest
    ? { visual: "Not answered", accessible: "Permission not answered" }
    : getPermissionStatus(item);
  return (
    <article
      className="acp-permission acp-permission--settled"
      role="group"
      aria-label={
        item.payload.source === "browser"
          ? "Browser permission"
          : "Permission request"
      }
      data-activity-state={item.toolState}
      data-acp-item-id={item.id}
    >
      <details>
        <summary>
          <ShieldCheck size={14} aria-hidden="true" />
          <span className="acp-permission__label">{item.payload.label}</span>
          <span aria-hidden="true"> · </span>
          <span
            className="acp-permission__status"
            role="status"
            aria-label={status.accessible}
            aria-live="off"
            aria-atomic="true"
          >
            {status.visual}
          </span>
        </summary>
        <p>{item.payload.summary}</p>
      </details>
    </article>
  );
}
