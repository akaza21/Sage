//! The Git commands Sage ran since it started, for the Editor's Output tab. Kept in memory only.

use std::{collections::VecDeque, fmt, path::Path, sync::LazyLock, time::Duration};

use tokio::sync::watch;

use crate::process::credential_helpers::scrub_credentials;

const MAX_LINES: usize = 500;
const MAX_LINE_CHARS: usize = 400;
const SECRET_NAMES: [&str; 6] = [
    "authorization",
    "header",
    "token",
    "password",
    "secret",
    "cookie",
];

static COMMANDS: LazyLock<watch::Sender<VecDeque<LoggedCommand>>> =
    LazyLock::new(watch::Sender::default);

#[derive(Clone)]
pub struct LoggedCommand {
    line: String,
    took: Duration,
    only_reads: bool,
}

impl fmt::Display for LoggedCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}ms]", self.line, self.took.as_millis())
    }
}

pub fn subscribe() -> watch::Receiver<VecDeque<LoggedCommand>> {
    COMMANDS.subscribe()
}

pub fn clear() {
    COMMANDS.send_modify(VecDeque::clear);
}

/// A repeated read replaces its earlier line, and reads leave first, so the checks Sage makes in
/// the background never push out a commit or a push.
pub(crate) fn record(root: &Path, args: &[&str], took: Duration, only_reads: bool) {
    let logged = LoggedCommand {
        line: line(root, args),
        took,
        only_reads,
    };
    COMMANDS.send_modify(|commands| {
        let repeated = |earlier: &LoggedCommand| only_reads && earlier.line == logged.line;
        if let Some(earlier) = commands.iter().position(repeated) {
            commands.remove(earlier);
        } else if commands.len() == MAX_LINES {
            let read = commands.iter().position(|command| command.only_reads);
            commands.remove(read.unwrap_or(0));
        }
        commands.push_back(logged);
    });
}

fn line(root: &Path, args: &[&str]) -> String {
    let settings = 2 * args.chunks(2).take_while(|pair| pair[0] == "-c").count();
    let folder = root.file_name().unwrap_or_default().to_string_lossy();
    let mut line = format!("{folder}> git");
    let mut is_message = false;
    for arg in args.iter().skip(settings) {
        let arg = if is_message || arg.starts_with("--message=") {
            "<message>".to_owned()
        } else {
            without_secrets(arg)
        };
        is_message = matches!(arg.as_str(), "-m" | "--message");
        line.push(' ');
        if arg.is_empty() || arg.contains(|c: char| c.is_whitespace() || c.is_control()) {
            line.push_str(&format!("{arg:?}"));
        } else {
            line.push_str(&arg);
        }
        if let Some((end, _)) = line.char_indices().nth(MAX_LINE_CHARS) {
            line.truncate(end);
            line.push('…');
            break;
        }
    }
    line
}

fn without_secrets(arg: &str) -> String {
    let mut arg = scrub_credentials(arg);
    let lower = arg.to_ascii_lowercase();
    let value_after = |name: &str, separators: [char; 2]| {
        let start = lower.find(name)?;
        lower[start + name.len()..]
            .find(separators)
            .map(|at| start + name.len() + at + 1)
    };
    let secret = SECRET_NAMES
        .iter()
        .filter_map(|name| value_after(name, [':', '=']))
        .chain(value_after("://", ['?', '#']))
        .min();
    if let Some(start) = secret {
        arg.truncate(start);
        arg.push_str("<redacted>");
    }
    arg
}
