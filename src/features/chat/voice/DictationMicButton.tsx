import { useCallback, useId, useRef } from "react";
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
    bindLevelTarget,
  } = d;
  const triggerRef = useRef<HTMLButtonElement>(null);
  const setButtonRef = useCallback(
    (node: HTMLButtonElement | null) => {
      triggerRef.current = node;
      bindLevelTarget?.(node);
    },
    [bindLevelTarget],
  );
  const popoverId = useId();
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
        ref={setButtonRef}
        type="button"
        className={className}
        aria-label={label}
        data-error={!!error || undefined}
        data-voice-ready={!!ready}
        data-voice-downloading={downloading || undefined}
        data-tooltip={error || label}
        disabled={disabled}
        aria-disabled={disabled || undefined}
        aria-pressed={listening}
        aria-haspopup={unready ? "dialog" : undefined}
        aria-expanded={unreadyOpen || undefined}
        aria-controls={unreadyOpen ? popoverId : undefined}
        onPointerDown={down}
        onKeyDown={down}
        onBlur={() => (stop.current = false)}
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => {
          if (unreadyOpen) d.closeUnready?.();
          else if (stop.current || listening) d.stop();
          else void d.start();
          stop.current = false;
        }}
      >
        {listening ? (
          <span className="composer__mic-bars" aria-hidden="true">
            <span />
            <span />
            <span />
          </span>
        ) : (
          <Mic aria-hidden="true" />
        )}
      </button>
      {unreadyOpen && Popover ? (
        <Popover
          id={popoverId}
          triggerRef={triggerRef}
          onClose={d.closeUnready!}
        />
      ) : null}
      {error ? (
        <span className="sr-only" role="alert">
          {error}
        </span>
      ) : null}
    </span>
  );
}
