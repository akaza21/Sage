//! On Unix a child started from an [`isolate`]d command leads a new process
//! group, and everything it starts joins that group unless it leaves on
//! purpose (`setsid`, `setpgid`). Killing the group ends a launcher together
//! with the children that still hold its pipes.
//!
//! Invariant: a group is signalled only while its leader is unreaped. Once
//! the leader is reaped and its group empties, the id may be reused.

use std::{io, os::unix::process::CommandExt, process::Command};

/// Starts the command's child as the leader of a new process group.
pub fn isolate(command: &mut Command) {
    command.process_group(0);
}

/// The process group a child of an [`isolate`]d command leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessGroup(libc::pid_t);

impl ProcessGroup {
    /// `leader` is the child's id; the group exists only if the child was
    /// started from an [`isolate`]d command.
    pub fn led_by(leader: u32) -> io::Result<Self> {
        libc::pid_t::try_from(leader)
            .ok()
            .filter(|&leader| leader > 0)
            .map(Self)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
    }

    /// Kills every process still in the group; true when the signal reached
    /// it or the group has no members left to kill.
    pub fn terminate(&self) -> bool {
        // SAFETY: killpg only sends a signal; the id names a group this
        // process created, and callers hold its leader unreaped.
        let sent = unsafe { libc::killpg(self.0, libc::SIGKILL) };
        let error = io::Error::last_os_error().raw_os_error();
        match reach(sent, error) {
            Reach::Members | Reach::Empty => true,
            Reach::Refused => refused_only_for_exited_members(self.0, error),
        }
    }

    /// True once the group has no member to signal. Signal 0 delivers
    /// nothing, so it may also ask after the leader is reaped: a reused id
    /// can only make the group look occupied.
    pub fn is_empty(&self) -> bool {
        // SAFETY: signal 0 only checks whether the group has members.
        let probed = unsafe { libc::killpg(self.0, 0) };
        reach(probed, io::Error::last_os_error().raw_os_error()) == Reach::Empty
    }
}

/// What a signal to the group says about it. Linux counts an unreaped
/// zombie as a member while macOS may not, so `ESRCH` is the definition of
/// empty on every Unix; any other refusal, such as `EPERM`, proves nothing
/// and counts as members still running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Members,
    Empty,
    Refused,
}

fn reach(result: libc::c_int, error: Option<i32>) -> Reach {
    match (result, error) {
        (0, _) => Reach::Members,
        (_, Some(libc::ESRCH)) => Reach::Empty,
        _ => Reach::Refused,
    }
}

/// macOS skips zombies when it signals a process group, and a group that
/// still exists, held by its unreaped leader, but has no process it may
/// signal answers `EPERM` (XNU `killpg1`). So a group whose members have all
/// exited refuses the kill exactly as one with a member Sage may not signal
/// does. True only when every member the kernel lists has exited.
#[cfg(target_os = "macos")]
fn refused_only_for_exited_members(group: libc::pid_t, error: Option<i32>) -> bool {
    /// More members than a contained launch ever has; a full listing proves
    /// nothing and counts as a refusal.
    const LISTED: usize = 256;
    if error != Some(libc::EPERM) {
        return false;
    }
    let mut members = [0 as libc::pid_t; LISTED];
    // SAFETY: the buffer is valid for its whole length in bytes.
    let listed = unsafe {
        libc::proc_listpgrppids(
            group,
            members.as_mut_ptr().cast(),
            std::mem::size_of_val(&members) as libc::c_int,
        )
    };
    // The listing includes zombies, so the unreaped leader is always in it:
    // zero members means the listing failed.
    let Ok(listed) = usize::try_from(listed) else {
        return false;
    };
    (1..LISTED).contains(&listed)
        && members[..listed]
            .iter()
            .filter(|&&member| member > 0)
            .all(|&member| has_exited(member))
}

/// A process that is gone or a zombie; any other answer counts as running.
#[cfg(target_os = "macos")]
fn has_exited(pid: libc::pid_t) -> bool {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the buffer holds one `proc_bsdinfo`, the size passed. A
    // nonzero `arg` makes the kernel describe zombies too.
    let filled = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            1,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if filled == size {
        // SAFETY: the kernel filled the whole struct.
        return unsafe { info.assume_init() }.pbi_status == libc::SZOMB;
    }
    filled <= 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// Elsewhere a refusal always means a member Sage may not signal: Linux
/// counts a zombie as signalled.
#[cfg(not(target_os = "macos"))]
fn refused_only_for_exited_members(_: libc::pid_t, _: Option<i32>) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
        thread,
        time::{Duration, Instant},
    };

    use super::*;

    fn alive(pid: libc::pid_t) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[test]
    fn killing_the_group_ends_the_children_its_leader_started() {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "sleep 30 & echo $!; wait"])
            .stdout(Stdio::piped());
        isolate(&mut command);
        let mut leader = command.spawn().unwrap();
        let group = ProcessGroup::led_by(leader.id()).unwrap();
        let mut line = String::new();
        BufReader::new(leader.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let descendant: libc::pid_t = line.trim().parse().unwrap();
        assert!(alive(descendant));

        assert!(group.terminate());
        leader.wait().unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        while alive(descendant) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!alive(descendant), "the group's descendant survived");
    }

    /// A leader and a second member of its group, both running.
    fn group_of_two() -> (ProcessGroup, std::process::Child, std::process::Child) {
        let mut command = Command::new("/bin/sleep");
        command.arg("30");
        isolate(&mut command);
        let leader = command.spawn().unwrap();
        let group = ProcessGroup::led_by(leader.id()).unwrap();
        let member = Command::new("/bin/sleep")
            .arg("30")
            .process_group(libc::pid_t::try_from(leader.id()).unwrap())
            .spawn()
            .unwrap();
        (group, leader, member)
    }

    #[test]
    fn a_group_is_occupied_while_any_member_runs_and_empty_once_all_are_gone() {
        let (group, mut leader, mut member) = group_of_two();
        assert!(!group.is_empty());

        leader.kill().unwrap();
        leader.wait().unwrap();
        assert!(!group.is_empty(), "a running member still occupies it");

        member.kill().unwrap();
        member.wait().unwrap();
        assert!(group.is_empty());
    }

    #[test]
    fn terminating_a_group_leaves_it_empty_once_its_members_are_reaped() {
        let (group, mut leader, mut member) = group_of_two();

        assert!(group.terminate());
        leader.wait().unwrap();
        member.wait().unwrap();

        assert!(group.is_empty());
    }

    /// A launch that ended on its own before teardown leaves only its
    /// unreaped leader, a zombie: nothing is left to kill. macOS answers that
    /// kill with `EPERM`.
    #[test]
    fn terminating_a_group_whose_leader_exited_unreaped_succeeds() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 0"]);
        isolate(&mut command);
        let mut leader = command.spawn().unwrap();
        let group = ProcessGroup::led_by(leader.id()).unwrap();
        // SAFETY: an all-zero siginfo_t is valid; WNOWAIT leaves the
        // leader unreaped once it has exited.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let waited = unsafe {
            libc::waitid(
                libc::P_PID,
                leader.id(),
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        assert_eq!(waited, 0, "{}", io::Error::last_os_error());

        assert!(group.terminate());
        leader.wait().unwrap();
        assert!(group.is_empty());
    }

    /// Linux keeps an unreaped zombie in its group; macOS may not count it.
    #[cfg(target_os = "linux")]
    #[test]
    fn on_linux_an_unreaped_member_still_occupies_the_group() {
        let (group, mut leader, mut member) = group_of_two();

        assert!(group.terminate());
        leader.wait().unwrap();
        assert!(!group.is_empty());

        member.wait().unwrap();
        assert!(group.is_empty());
    }

    #[test]
    fn a_group_with_no_member_counts_as_empty_and_a_refusal_as_occupied() {
        assert_eq!(reach(0, None), Reach::Members);
        assert_eq!(reach(-1, Some(libc::ESRCH)), Reach::Empty);
        assert_eq!(reach(-1, Some(libc::EPERM)), Reach::Refused);
        assert_eq!(reach(-1, None), Reach::Refused);
    }

    #[test]
    fn a_child_id_that_is_not_a_process_id_names_no_group() {
        assert!(ProcessGroup::led_by(0).is_err());
        assert!(ProcessGroup::led_by(u32::MAX).is_err());
    }
}
