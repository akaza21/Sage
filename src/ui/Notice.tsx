import { useState, type ReactNode } from "react";
import { CircleAlert, Info, TriangleAlert, X } from "./leanIcons";
import "./notice.css";

export type NoticeSeverity = "info" | "warning" | "blocking";

export interface NoticeProps {
  /** Problem kind and owning session, turn, or resource; never message text. */
  identity: string;
  severity: NoticeSeverity;
  message: ReactNode;
  action?: { label: string; onClick: () => void };
  details?: ReactNode;
  progress?: boolean;
  /** Historical failures are readable without replaying a live announcement. */
  announce?: boolean;
  /** Hides this notice; its owner remembers the dismissal. */
  onDismiss?: () => void;
}

export function Notice(props: NoticeProps) {
  return <NoticeContent key={props.identity} {...props} />;
}

function NoticeContent({
  identity,
  severity,
  message,
  action,
  details,
  progress,
  announce = true,
  onDismiss,
}: NoticeProps) {
  const [expanded, setExpanded] = useState(false);
  const error = severity === "blocking";
  const warning = severity === "warning";
  const live = (error || warning) && announce;
  // Undefined is unannounced; false permanently quiets this identity.
  const [announcement, setAnnouncement] = useState<
    { message: ReactNode } | false
  >();
  // Settle announcement state before committing changed copy to the tree.
  // Identity changes remount this bounded state; StrictMode replays preserve it.
  if (live && announcement === undefined) setAnnouncement({ message });
  else if (announcement && announcement.message !== message)
    setAnnouncement(false);
  const Icon = error ? CircleAlert : warning ? TriangleAlert : Info;
  return (
    <div
      className={`notice notice--${severity}`}
      aria-live={
        progress
          ? "polite"
          : live && announcement
            ? error
              ? "assertive"
              : "polite"
            : "off"
      }
      data-notice-identity={identity}
      // Screen readers read an inserted alert, not an inserted polite region, so
      // an announcing warning is an alert too; aria-live keeps it polite.
      role={live ? "alert" : progress ? "status" : undefined}
    >
      <Icon size={14} />
      <div className="notice__body">
        <span className="sr-only">
          {error ? "Error: " : warning ? "Warning: " : ""}
        </span>
        <span className="notice__message">{message}</span>
        {action || details ? (
          <div className="notice__actions">
            {action ? (
              <button
                type="button"
                className="notice__action"
                onClick={action.onClick}
              >
                {action.label}
              </button>
            ) : null}
            {details ? (
              <button
                type="button"
                className="notice__text-link"
                aria-expanded={expanded}
                onClick={() => setExpanded(!expanded)}
              >
                Details
              </button>
            ) : null}
          </div>
        ) : null}
        {details && expanded ? (
          <div className="notice__details" aria-live="off">
            {details}
          </div>
        ) : null}
      </div>
      {onDismiss ? (
        <button
          type="button"
          className="notice__dismiss"
          aria-label="Dismiss"
          onClick={onDismiss}
        >
          <X size={14} aria-hidden="true" />
        </button>
      ) : null}
    </div>
  );
}
