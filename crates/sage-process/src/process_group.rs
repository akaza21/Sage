//! On Unix a child started from an [`isolate`]d command leads a new process
//! group, and everything it starts joins that group unless it leaves on
//! purpose (`setsid`, `setpgid`). Killing the group ends a launcher together
//! with the children that still hold its pipes.
//!
//! Invariant: a group is signalled only while its leader is unreaped. Once
//! the leader is reaped and its group empties, the id may be reused.

use std::{
    io,
    os::unix::process::CommandExt,
    process::Command,
    thread,
    time::{Duration, Instant},
};

const GRACE_POLL_INTERVAL: Duration = Duration::from_millis(10);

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
        reach(sent, io::Error::last_os_error().raw_os_error()) != Reach::Refused
    }

    /// Sends `SIGTERM` to the group, waits up to `grace` for all live members
    /// to exit, and escalates to `SIGKILL` if any remain.
    pub fn terminate_gracefully(&self, grace: Duration) -> bool {
        match self.ask_to_end() {
            Reach::Empty => return true,
            Reach::Refused => return self.terminate(),
            Reach::Members => {}
        }
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            if self.no_live_members() {
                return true;
            }
            thread::sleep(
                GRACE_POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())),
            );
        }
        self.no_live_members() || self.terminate()
    }

    pub(crate) async fn end_on_request(&self, grace: Duration) {
        if self.ask_to_end() != Reach::Members {
            return;
        }
        let deadline = Instant::now() + grace;
        while !self.no_live_members() && Instant::now() < deadline {
            tokio::time::sleep(GRACE_POLL_INTERVAL).await;
        }
    }

    fn ask_to_end(&self) -> Reach {
        // SAFETY: killpg targets a group this process created while leader is unreaped.
        let sent = unsafe { libc::killpg(self.0, libc::SIGTERM) };
        reach(sent, io::Error::last_os_error().raw_os_error())
    }

    fn no_live_members(&self) -> bool {
        self.is_empty() || (self.leader_exited() && !other_live_members(self.0))
    }

    fn leader_exited(&self) -> bool {
        // SAFETY: siginfo_t is plain data and all-zero is a valid representation.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: WNOWAIT checks leader exit without reaping it so the PGID stays reserved.
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                self.0 as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if rc != 0 {
            return false;
        }
        #[cfg(target_os = "linux")]
        // SAFETY: waitid populated child fields of siginfo_t on rc == 0.
        let pid = unsafe { info.si_pid() };
        #[cfg(not(target_os = "linux"))]
        let pid = info.si_pid;
        pid != 0
    }

    /// True once the group has no member to signal. Signal 0 delivers
    /// nothing, so it may also ask after the leader is reaped: a reused id
    /// can only make the group look occupied.
    pub fn is_empty(&self) -> bool {
        // SAFETY: signal 0 only checks whether the group has members.
        let probed = unsafe { libc::killpg(self.0, 0) };
        reach(probed, io::Error::last_os_error().raw_os_error()) == Reach::Empty
    }

    /// Best-effort bounded list of live member PIDs in this process group
    /// (for memory telemetry only; never used as teardown authority).
    pub fn member_pids(&self, cap: usize) -> Vec<u32> {
        member_pids_os(self.0, cap)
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

#[cfg(target_os = "linux")]
const MAX_PROC_SCAN_ENTRIES: usize = 65_536;

#[cfg(target_os = "linux")]
fn is_live_group_member(pid: libc::pid_t, pgid: libc::pid_t) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let Some((_, rest)) = stat.rsplit_once(')') else {
        return false;
    };
    let mut f = rest.split_whitespace();
    let state = f.next();
    f.nth(1).and_then(|s| s.parse().ok()) == Some(pgid) && !matches!(state, Some("Z" | "X"))
}

#[cfg(target_os = "linux")]
fn other_live_members(pgid: libc::pid_t) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return true;
    };
    for (i, entry) in entries.enumerate() {
        if i >= MAX_PROC_SCAN_ENTRIES {
            return true;
        }
        let Some(pid) = entry
            .ok()
            .and_then(|e| e.file_name().into_string().ok())
            .and_then(|s| s.parse::<libc::pid_t>().ok())
            .filter(|&p| p > 0 && p != pgid)
        else {
            continue;
        };
        if is_live_group_member(pid, pgid) {
            return true;
        }
    }
    false
}

#[cfg(target_os = "linux")]
fn member_pids_os(pgid: libc::pid_t, cap: usize) -> Vec<u32> {
    if cap == 0 {
        return Vec::new();
    }
    let mut pids = Vec::new();
    if let Ok(leader) = u32::try_from(pgid)
        && is_live_group_member(pgid, pgid)
    {
        pids.push(leader);
        if pids.len() >= cap {
            return pids;
        }
    }
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.take(MAX_PROC_SCAN_ENTRIES) {
        let Some(pid) = entry
            .ok()
            .and_then(|e| e.file_name().into_string().ok())
            .and_then(|s| s.parse::<libc::pid_t>().ok())
            .filter(|&p| p > 0 && p != pgid)
        else {
            continue;
        };
        if is_live_group_member(pid, pgid)
            && let Ok(pid_u32) = u32::try_from(pid)
        {
            pids.push(pid_u32);
            if pids.len() >= cap {
                break;
            }
        }
    }
    pids
}

#[cfg(not(target_os = "linux"))]
fn other_live_members(_pgid: libc::pid_t) -> bool {
    // Non-Linux (macOS/BSD): `killpg(pgid, 0)` returns `ESRCH` once only the
    // unreaped zombie leader remains, so `!is_empty()` implies live members.
    true
}

#[cfg(target_os = "macos")]
fn member_pids_os(pgid: libc::pid_t, cap: usize) -> Vec<u32> {
    if cap == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    // SAFETY: `getpgid` only queries the process group id for `pgid`.
    if unsafe { libc::getpgid(pgid) } == pgid
        && let Ok(leader) = u32::try_from(pgid)
    {
        out.push(leader);
        if out.len() >= cap {
            return out;
        }
    }
    // SAFETY: passing null buffer with size 0 queries the current PID count.
    let estimated = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if estimated < 1 {
        return out;
    }
    let slots = (estimated as usize).saturating_add(32).min(65_536);
    let mut buf: Vec<libc::pid_t> = vec![0; slots];
    let bytes = (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: `buf` is an initialized `pid_t` buffer of exact byte length `bytes`.
    let listed = unsafe { libc::proc_listallpids(buf.as_mut_ptr().cast(), bytes) };
    if listed < 1 {
        return out;
    }
    let n = (listed as usize).min(buf.len());
    for &pid in &buf[..n] {
        if pid <= 0 || pid == pgid {
            continue;
        }
        // SAFETY: `getpgid` only queries the process group id for `pid`.
        if unsafe { libc::getpgid(pid) } == pgid
            && let Ok(pid_u32) = u32::try_from(pid)
        {
            out.push(pid_u32);
            if out.len() >= cap {
                break;
            }
        }
    }
    out
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn member_pids_os(pgid: libc::pid_t, cap: usize) -> Vec<u32> {
    if cap == 0 {
        return Vec::new();
    }
    // SAFETY: `getpgid` only queries the process group id for `pgid`.
    if unsafe { libc::getpgid(pgid) } == pgid
        && let Ok(leader) = u32::try_from(pgid)
    {
        return vec![leader];
    }
    Vec::new()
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
