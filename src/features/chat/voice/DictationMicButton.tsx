import { useRef } from "react";
import { Mic } from "../../../ui/leanIcons";
import type { useFieldDictation } from "./useFieldDictation";

export function DictationMicButton({
  dictation: d,
  className = "pill-button composer__mic",
}: {
  dictation: Omit<ReturnType<typeof useFieldDictation>, "Popover"> & {
    Popover?: ReturnType<typeof useFieldDictation>["Popover"];
  };
  className?: string;
}) {
  const {
    supported,
    ready,
    downloading,
    disabled,
    listening,
    error,
    unreadyOpen,
    Popover,
  } = d;
  const stop = useRef(false);
  const down = (e: { type: string; key?: string; repeat?: boolean }) =>
    e.repeat ||
    (e.type === "keydown" && e.key !== " " && e.key !== "Enter") ||
    (stop.current = listening);
  const unready = supported && !ready;
  const label = listening
    ? "Stop dictation"
    : !supported
      ? "Voice input unavailable"
      : unready
        ? "Offline voice model required"
        : "Start dictation";

  return (
    <span className="voice-mic-wrap">
      <button
        type="button"
        className={className}
        aria-label={label}
        data-error={!!error || undefined}
        data-voice-ready={!!ready}
        data-voice-downloading={downloading || undefined}
        data-tooltip={error || label}
        disabled={disabled}
        aria-disabled={disabled || unready || undefined}
        aria-pressed={listening}
        aria-expanded={unreadyOpen || undefined}
        onPointerDown={down}
        onKeyDown={down}
        onBlur={() => (stop.current = false)}
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => {
          if (stop.current || listening) d.stop();
          else void d.start();
          stop.current = false;
        }}
      >
        <Mic aria-hidden="true" />
      </button>
      {unreadyOpen && Popover ? <Popover onClose={d.closeUnready!} /> : null}
      {error ? (
        <span className="sr-only" role="alert">
          {error}
        </span>
      ) : null}
    </span>
  );
}
