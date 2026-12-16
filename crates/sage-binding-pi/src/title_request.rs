use sage_acp_core::{
    AdapterRuntimeError, TITLE_DEADLINE, TitleExchange, TitleProcess, TitleReply, TitleStdout,
};
use std::{process::Command, time::Instant};
use tokio::sync::Semaphore;

pub(super) use sage_acp_core::{TitleOutcome, TitleProcess as TitleRequest};

static CAPACITY: Semaphore = Semaphore::const_new(1);

#[cfg_attr(
    not(any(test, feature = "test-support")),
    expect(unreachable_pub, reason = "re-exported for test support only")
)]
pub const TITLE_ARGS: &[&str] = &[
    "--mode",
    "rpc",
    "--no-session",
    "--no-tools",
    "--no-extensions",
    "--no-mcp",
    "--no-skills",
    "--no-prompt-templates",
    "--no-context-files",
    "--no-themes",
    "--thinking",
    "off",
    "--append-system-prompt",
    "",
    "--system-prompt",
    "Output ONLY a 3-6 word chat title (max 50 chars) on a single line. Never answer the user message, never explain, never add quotes, bullets, or markdown.",
];

static EXCHANGE: TitleExchange = TitleExchange {
    harness: "pi",
    capacity: &CAPACITY,
    encode: rpc_prompt,
    close_stdin: false,
    read: rpc_reply,
};

fn rpc_prompt(input: &str) -> Vec<u8> {
    let mut line = serde_json::json!({"type":"prompt","id":"title","message":input})
        .to_string()
        .into_bytes();
    line.push(b'\n');
    line
}

fn rpc_reply(stdout: TitleStdout) -> TitleReply {
    Box::pin(super::title_reply::read_title(stdout))
}

pub(super) fn start(command: Command, input: &str) -> Result<TitleRequest, AdapterRuntimeError> {
    TitleProcess::spawn(command, input, Instant::now() + TITLE_DEADLINE, &EXCHANGE)
}
