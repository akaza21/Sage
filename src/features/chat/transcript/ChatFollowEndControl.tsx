import { memo, useEffect, type RefObject } from "react";
import { useAcpPageSelect } from "../../../app/acp/acpPageSelectors";
import { ArrowDown } from "../../../ui/leanIcons";
import { useFollowEnd } from "./useFollowEnd";

export const ChatFollowEndControl = memo(function ChatFollowEndControl({
  chatId,
  useNativeAcp = false,
  ownerKey,
  revision,
  sendKey,
  running,
  transcriptRef,
  contentRef,
  endRef,
}: {
  chatId?: string;
  useNativeAcp?: boolean;
  ownerKey: string;
  revision: string | number | undefined;
  sendKey?: string | number | null;
  running?: boolean;
  transcriptRef: RefObject<HTMLDivElement | null>;
  contentRef: RefObject<HTMLDivElement | null>;
  endRef: RefObject<HTMLDivElement | null>;
}) {
  const liveRevision = useAcpPageSelect(chatId, (page) =>
    useNativeAcp ? (page?.projectionRevision ?? "") : "",
  );
  const effectiveRevision =
    useNativeAcp && liveRevision
      ? `${revision ?? ""}:${liveRevision}`
      : revision;
  const { showJumpToLatest, updateFollowEnd, jumpToLatest } = useFollowEnd({
    ownerKey,
    revision: effectiveRevision,
    sendKey,
    running,
    transcriptRef,
    contentRef,
    endRef,
  });
  useEffect(() => {
    const transcript = transcriptRef.current;
    if (!transcript) return;
    transcript.addEventListener("scroll", updateFollowEnd, { passive: true });
    return () => transcript.removeEventListener("scroll", updateFollowEnd);
  }, [transcriptRef, updateFollowEnd]);
  const jumpLabel =
    showJumpToLatest === "activity"
      ? "New activity below. Jump to latest"
      : "Jump to latest";
  return (
    <button
      className="chat-follow-end"
      type="button"
      hidden={!showJumpToLatest}
      data-mode={showJumpToLatest === "activity" ? "activity" : undefined}
      aria-label={jumpLabel}
      title={jumpLabel}
      onClick={jumpToLatest}
    >
      <ArrowDown size={24} aria-hidden="true" />
    </button>
  );
});
