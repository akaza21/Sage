import { useState, type ComponentProps, type ReactNode } from "react";

export function AnswerActionButton({
  label,
  ...props
}: { label: string } & Omit<
  ComponentProps<"button">,
  "aria-label" | "className" | "title" | "type"
>) {
  return (
    <button
      {...props}
      type="button"
      className="chat-transcript-actions__button"
      aria-label={label}
      data-tooltip={label}
    />
  );
}

export function TurnDaySeparator({ timestamp }: { timestamp: number | null }) {
  if (timestamp === null) return null;
  return (
    <div className="chat-transcript-day sr-only" role="separator">
      <time dateTime={new Date(timestamp).toISOString()}>
        {dayTimeLabel(timestamp)}
      </time>
    </div>
  );
}

export function chatTimestamp(createdAt: number) {
  if (!Number.isFinite(createdAt) || createdAt <= 0) return null;
  const timestamp = new Date(createdAt);
  if (Number.isNaN(timestamp.getTime())) return null;
  return {
    dateTime: timestamp.toISOString(),
    label: timeOfDayLabel(createdAt),
  };
}

export function dayTimeLabel(timestamp: number): string {
  const date = new Date(timestamp);
  const now = new Date();
  const localDay = date.toDateString();
  const sameDay = localDay === now.toDateString();
  const yesterday = new Date(now);
  yesterday.setDate(yesterday.getDate() - 1);
  const priorDay = localDay === yesterday.toDateString();
  const day = sameDay
    ? "Today"
    : priorDay
      ? "Yesterday"
      : new Intl.DateTimeFormat(undefined, {
          month: "short",
          day: "numeric",
          year:
            date.getFullYear() === now.getFullYear() ? undefined : "numeric",
        }).format(date);
  return `${day} ${timeOfDayLabel(timestamp)}`;
}

function timeOfDayLabel(timestamp: number): string {
  return new Intl.DateTimeFormat(undefined, {
    hour: "numeric",
    minute: "2-digit",
  }).format(timestamp);
}

/**
 * Clamps a long prompt to six lines. The fade and Expand show only while the
 * text overflows (a scroll-state container query), so nothing is measured.
 */
export function UserPromptClamp({ children }: { children: ReactNode }) {
  const [expanded, setExpanded] = useState(false);
  return (
    <div className="acp-message__clamp" data-expanded={expanded || undefined}>
      {children}
      {expanded ? null : (
        <button
          type="button"
          className="acp-message__expand"
          onClick={() => setExpanded(true)}
        >
          Expand
        </button>
      )}
    </div>
  );
}
