//! Commands waiting for a page: a newer one replaces those it makes useless (`#1439`).

use std::collections::VecDeque;

use super::cdp_input::ScrollPending;
use super::warm_start::WorkerCommand;

const MAX_QUEUED_CMDS: usize = 64;

pub(super) fn enqueue_worker_command(
    pending_cmds: &mut VecDeque<(u64, WorkerCommand)>,
    pending_scroll: &mut ScrollPending,
    seq: u64,
    cmd: WorkerCommand,
) {
    use WorkerCommand as C;
    // Ignore obsolete hover/capture commands while a Freeze is already queued (#1439).
    if matches!(&cmd, C::CommentHover(_, _) | C::CaptureFrame) || is_pointer_move(&cmd) {
        let freeze_pending = pending_cmds
            .iter()
            .rev()
            .find_map(|(_, c)| match c {
                C::SetFrozen(frozen) => Some(*frozen),
                _ => None,
            })
            .unwrap_or(false);
        if freeze_pending {
            return;
        }
    }

    if matches!(&cmd, C::SetFrozen(true) | C::SetScreencast(false)) {
        (pending_scroll.dx, pending_scroll.dy) = (0.0, 0.0);
        pending_cmds.retain(|(_, c)| {
            !is_pointer_move(c) && !matches!(c, C::CommentHover(_, _) | C::CaptureFrame)
        });
    }

    if matches!(&cmd, C::Navigate(_) | C::GoBack | C::GoForward | C::Reload) {
        (pending_scroll.dx, pending_scroll.dy) = (0.0, 0.0);
        pending_cmds.retain(|(_, e)| {
            matches!(
                e,
                C::Autofill { .. }
                    | C::SetScreencast(_)
                    | C::SetViewport(_)
                    | C::SetColorScheme(_)
                    | C::SetFrozen(_)
                    | C::SetMuted(_)
                    | C::SetConsoleSubscribed(_)
            )
        });
    } else if matches!(
        &cmd,
        C::CommentPickElement { .. } | C::CommentPickArea { .. }
    ) {
        pending_cmds.retain(|(_, c)| !matches!(c, C::CommentHover(_, _)));
    } else if is_pointer_move(&cmd) {
        pending_cmds.retain(|(_, c)| !is_pointer_move(c));
    } else if matches!(&cmd, C::SetViewport(_)) {
        pending_cmds.retain(|(_, c)| !matches!(c, C::SetViewport(_) | C::CaptureFrame));
    } else if matches!(&cmd, C::CaptureFrame) {
        pending_cmds.retain(|(_, c)| !matches!(c, C::CaptureFrame));
        if pending_viewport_covers_capture(pending_cmds, seq) {
            return;
        }
    } else if matches!(
        &cmd,
        C::SetColorScheme(_)
            | C::Find { step: 0, .. }
            | C::ClearFind
            | C::SetScreencast(_)
            | C::SetFrozen(_)
            | C::SetMuted(_)
            | C::CommentHover(_, _)
            | C::SetConsoleSubscribed(_)
            | C::SyncSandboxMarks(_)
    ) {
        let tag = std::mem::discriminant(&cmd);
        pending_cmds.retain(|(_, c)| std::mem::discriminant(c) != tag);
    }
    if pending_cmds.len() >= MAX_QUEUED_CMDS
        && let Some(pos) = pending_cmds
            .iter()
            .position(|(_, c)| !matches!(c, C::Autofill { .. } | C::SetScreencast(_)))
    {
        pending_cmds.remove(pos);
    }
    pending_cmds.push_back((seq, cmd));
}

fn pending_viewport_covers_capture(cmds: &VecDeque<(u64, WorkerCommand)>, seq: u64) -> bool {
    use WorkerCommand as C;
    cmds.iter()
        .rposition(|(s, c)| *s == seq && matches!(c, C::SetViewport(_)))
        .is_some_and(|i| {
            cmds.iter()
                .skip(i + 1)
                .all(|(_, c)| matches!(c, C::SetFrozen(_) | C::SetScreencast(_) | C::SetMuted(_)))
        })
}

fn is_pointer_move(cmd: &WorkerCommand) -> bool {
    matches!(
        cmd,
        WorkerCommand::Pointer {
            kind: "mouseMoved",
            ..
        }
    )
}
