import { useState } from "react";
import {
  useSettingsWorkbench,
  settingsTransitionStore,
} from "./state/selectors";
import { errorMessage } from "../../domain/errors";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import { countStaleChats } from "./api/settingsApi";
import { ConfirmDialog } from "../../ui/ConfirmDialog";
import { Notice } from "../../ui/Notice";
import { loadChatArchiveActions } from "../chat";
import { SettingsRow } from "./SettingsRow";
import { useProjectTransitioning } from "../../app/workbenchReads";

const DAY = 86_400_000;
const PRESETS = [30, 90, 180];
const DESKTOP_ONLY = "Deleting old chats is available in the desktop app.";
const chats = (count: number) => `${count} chat${count === 1 ? "" : "s"}`;

/** Deletes, in every project, the chats not used since a chosen point. */
export function AgentDataSettings() {
  const native = isTauriRuntime();
  const transitioning = useProjectTransitioning();
  const [days, setDays] = useState(90);
  const [confirm, setConfirm] = useState<{
    cutoff: number;
    count: number;
  } | null>(null);
  const [status, setStatus] = useState<{
    busy?: boolean;
    message?: string;
    error?: string;
  }>({});

  async function run(work: () => Promise<void>) {
    if (!native) return setStatus({ message: DESKTOP_ONLY });
    setStatus({ busy: true });
    try {
      await work();
    } catch (cause) {
      setStatus({ error: errorMessage(cause) });
    }
  }
  // The count fixes the cutoff, so the delete removes what was counted.
  const review = () =>
    run(async () => {
      const cutoff = Date.now() - days * DAY;
      const count = await countStaleChats(cutoff);
      setStatus(count ? {} : { message: `No chats older than ${days} days.` });
      if (count) setConfirm({ cutoff, count });
    });
  const remove = (cutoff: number) =>
    run(async () => {
      setConfirm(null);
      const actions = await loadChatArchiveActions();
      const { committed, stopped } = await actions.cleanUpProjectData(
        settingsTransitionStore,
        "delete_stale_chats",
        { cutoff },
      );
      // A cleanup that stopped part way reports why beside what it removed.
      setStatus(
        stopped
          ? { error: stopped }
          : committed
            ? { message: "Old chats deleted." }
            : {
                error:
                  useSettingsWorkbench.getState().error ?? "Nothing deleted.",
              },
      );
    });

  const note = status.message ?? (native ? undefined : DESKTOP_ONLY);

  return (
    <>
      <div className="agent-settings__card">
        <SettingsRow
          title="Delete old chats"
          description="Deletes unused chats across all projects. Pinned and running chats are kept."
          notice={
            status.error ? (
              <Notice
                identity="settings:delete-old-chats"
                severity="warning"
                message={status.error}
              />
            ) : null
          }
        >
          <select
            className="select"
            aria-label="Delete chats older than"
            value={days}
            disabled={status.busy}
            onChange={(event) => setDays(Number(event.target.value))}
          >
            {PRESETS.map((preset) => (
              <option value={preset} key={preset}>
                Older than {preset} days
              </option>
            ))}
          </select>
          <button
            className="button button--compact"
            type="button"
            disabled={status.busy || transitioning}
            onClick={() => void review()}
          >
            Delete…
          </button>
        </SettingsRow>
      </div>
      {note ? <p role="status">{note}</p> : null}
      {confirm ? (
        <ConfirmDialog
          title={`Delete ${chats(confirm.count)}?`}
          description={`${chats(confirm.count)} not used in the last ${days} days will be permanently deleted. This can't be undone.`}
          confirmLabel={`Delete ${chats(confirm.count)}`}
          onCancel={() => setConfirm(null)}
          onConfirm={() => void remove(confirm.cutoff)}
        />
      ) : null}
    </>
  );
}
