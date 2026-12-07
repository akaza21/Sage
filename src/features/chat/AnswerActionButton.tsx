import type { ComponentProps } from "react";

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
