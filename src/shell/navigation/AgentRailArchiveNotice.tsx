import { useEffect, useRef, useState } from "react";
import { useNativePageLayer } from "../../ui/nativePageLayers";
import { useWorkbenchStore } from "../../app/store";
import { chatPlacement } from "../../app/chat/openChat";
import {
  setAgentRailArchiveUndo,
  useAgentRailInteractions,
} from "./agentRailInteractions";

export function AgentRailArchiveNotice() {
  const { undo } = useAgentRailInteractions();
  const transitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const restoreChat = useWorkbenchStore((state) => state.restoreChat);
  const [saving, setSaving] = useState(false);
  const noticeRef = useRef<HTMLDivElement>(null);
  useNativePageLayer(noticeRef, { open: Boolean(undo) });
  const archived = useWorkbenchStore(
    (state) =>
      !undo || chatPlacement(state, undo.projectId, undo.chatId).archived,
  );
  useEffect(() => {
    if (undo && !archived && !transitioning)
      setAgentRailArchiveUndo(null, undo);
  }, [archived, transitioning, undo]);
  if (!undo) return null;
  const clear = () => setAgentRailArchiveUndo(null, undo);
  return (
    <div ref={noticeRef} role="status" className="rail-undo">
      <span title={undo.title}>Archived {undo.title}</span>
      <button
        type="button"
        className="rail-undo__btn"
        disabled={transitioning || saving}
        aria-label="Undo archive"
        onClick={() => {
          setSaving(true);
          void restoreChat(undo.chatId, undo.projectId)
            .then((committed) => {
              if (committed) clear();
            })
            .finally(() => setSaving(false));
        }}
      >
        Undo
      </button>
      <button
        type="button"
        className="rail-undo__x"
        aria-label="Dismiss archive notice"
        onClick={clear}
      >
        ×
      </button>
    </div>
  );
}
