//! The Git commands Sage ran since it started, for the Editor's Output tab. Kept in memory only.

use std::{collections::VecDeque, sync::LazyLock, time::Duration};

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

static LINES: LazyLock<watch::Sender<VecDeque<String>>> = LazyLock::new(watch::Sender::default);

pub fn subscribe() -> watch::Receiver<VecDeque<String>> {
    LINES.subscribe()
}

pub fn clear() {
    LINES.send_modify(VecDeque::clear);
}

pub(crate) fn record(args: &[&str], took: Duration) {
    let line = line(args, took);
    LINES.send_modify(|lines| {
        if lines.len() == MAX_LINES {
            lines.pop_front();
        }
        lines.push_back(line);
    });
}

fn line(args: &[&str], took: Duration) -> String {
    let settings = 2 * args.chunks(2).take_while(|pair| pair[0] == "-c").count();
    let mut line = "> git".to_owned();
    for arg in args.iter().skip(settings) {
        let arg = without_secrets(arg);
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
    format!("{line} [{}ms]", took.as_millis())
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
