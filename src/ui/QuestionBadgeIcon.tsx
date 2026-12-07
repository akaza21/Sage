import type { ComponentPropsWithRef } from "react";
import { Activity, useState, type ReactNode } from "react";
/** Circular question icon with an accent notification dot. */
export function QuestionBadgeIcon({
  size = 16,
  className,
}: {
  size?: number;
  className?: string;
}) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 18 18"
      fill="none"
      className={className}
      aria-hidden="true"
    >
      <path
        d="M15.1 7.6A6.5 6.5 0 1 1 10.4 2.9"
        stroke="currentColor"
        strokeWidth="1.35"
        strokeLinecap="round"
      />
      <path
        d="M7.15 7.1a1.85 1.85 0 0 1 3.55.65c0 1.15-1.7 1.45-1.7 2.45"
        stroke="currentColor"
        strokeWidth="1.35"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <circle cx="9" cy="12.6" r="0.8" fill="currentColor" />
      <circle cx="14.2" cy="3.8" r="2.2" fill="var(--color-accent)" />
    </svg>
  );
}

export function RetainedActivity({
  visible,
  children,
}: {
  visible: boolean;
  children: ReactNode;
}) {
  const [visited, setVisited] = useState(visible);
  if (visible && !visited) setVisited(true);
  if (!visited) return null;
  return <Activity mode={visible ? "visible" : "hidden"}>{children}</Activity>;
}

type Props = Omit<ComponentPropsWithRef<"button">, "type" | "aria-label"> & {
  "aria-label": string;
};

export function IconButton({
  "aria-label": label,
  title,
  className,
  ...props
}: Props) {
  return (
    <button
      {...props}
      className={className ? `icon-button ${className}` : "icon-button"}
      type="button"
      aria-label={label}
      // A disabled button gets no pointer events in WebKit, so it keeps the
      // native title there and everywhere.
      title={title ?? (props.disabled ? label : undefined)}
    />
  );
}
