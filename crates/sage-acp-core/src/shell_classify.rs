//! Shared fail-closed read-only shell command classifier used by both `sage-acp-runtime`
//! (`edit_scope`) and harness bindings (`sage-binding-codex` explore classification) (`Z1`/`W1`/`V2`/`T1`).
//!
//! Security model (T1 final simplification): shell wrappers and interpreters (`bash`, `sh`, `zsh`,
//! `cmd`, `powershell`, `pwsh`, `wsl`, `python`, `node`, `env`, `busybox`, etc., at any path) are
//! NEVER read-only. A command may classify read-only ONLY IF its raw text is strictly plain ASCII
//! with no quotes (`'`, `"`, `` ` ``, or Unicode curly quotes), no globs or brackets (`*`, `?`,
//! `[`, `]`), no backslash escapes, no newlines/continuations, no shell metacharacters (`$ ; & | <
//! > ^ ( ) { } ~ % !`), a bare verb name as the first token (no path separators and no extension),
//! and every flag/switch/positional shape admitted by that verb's allowlist. Everything else fails
//! closed (`true`).

#[path = "shell_classify_specs.rs"]
mod specs;

use specs::*;

const NO_FLAGS: FlagSpec = FlagSpec {
    short_bool: "",
    short_val: "",
    long_bool: "",
    long_val: "",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
    allow_win_paths: false,
};

fn has_word(table: &str, needle: &str) -> bool {
    table.split_whitespace().any(|w| w == needle)
}

/// Returns `true` unless `command` is proven strictly plain and read-only.
pub fn shell_command_may_mutate(command: &str) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty() || !is_plain_ascii_base(trimmed) {
        return true;
    }
    let tokens: Vec<&str> = trimmed.split_ascii_whitespace().collect();
    let Some((&first, rest)) = tokens.split_first() else {
        return true;
    };
    !segment_is_read_only(first, rest)
}

/// Strict plain-command character gate: ASCII only, no control chars/newlines, no quotes of any
/// kind, no globs or bracket wildcards (`* ? [ ]`), and no shell operators/expansions
/// (`$ ; & | < > ^ ( ) { } ~ % !`). Windows path separators (`\`) are checked per verb below.
fn is_plain_ascii_base(s: &str) -> bool {
    s.bytes().all(|b| {
        b.is_ascii()
            && b >= 0x20
            && b != 0x7f
            && !matches!(
                b,
                b'\''
                    | b'"'
                    | b'`'
                    | b'*'
                    | b'?'
                    | b'['
                    | b']'
                    | b'$'
                    | b';'
                    | b'&'
                    | b'|'
                    | b'<'
                    | b'>'
                    | b'^'
                    | b'('
                    | b')'
                    | b'{'
                    | b'}'
                    | b'~'
                    | b'%'
                    | b'!'
            )
    })
}

/// Bare verb name with no path separators (`/`, `\`) and no extension (`.`).
fn is_bare_verb(tok: &str) -> bool {
    !tok.is_empty() && tok.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Validates verb-specific path characters across argument tokens: rejects forward-slash UNC paths
/// (`//host/share`), and admits backslash ONLY on Windows-path verbs as a single internal path
/// separator between safe path bytes (never leading, trailing, or doubled `\\`).
fn args_chars_allowed(rest: &[&str], allow_win_paths: bool) -> bool {
    rest.iter().all(|tok| {
        if tok.starts_with("//") {
            return false;
        }
        let bytes = tok.as_bytes();
        for (idx, &b) in bytes.iter().enumerate() {
            if b == b'\\' {
                if !allow_win_paths || idx == 0 || idx + 1 == bytes.len() {
                    return false;
                }
                let prev = bytes[idx - 1];
                let next = bytes[idx + 1];
                let prev_ok = prev.is_ascii_alphanumeric()
                    || matches!(prev, b'.' | b'_' | b'-' | b':' | b'\\');
                let next_ok =
                    next.is_ascii_alphanumeric() || matches!(next, b'.' | b'_' | b'-' | b'\\');
                if bytes[0] == b'\\' || !prev_ok || !next_ok {
                    return false;
                }
            }
        }
        true
    })
}

fn segment_is_read_only(first: &str, rest: &[&str]) -> bool {
    if !is_bare_verb(first) {
        return false;
    }
    match first.to_ascii_lowercase().as_str() {
        "ls" => check_posix_flags(rest, LS_SPEC),
        "dir" => check_posix_flags(rest, DIR_SPEC),
        "pwd" => check_posix_flags(rest, PWD_SPEC),
        "cat" => check_posix_flags(rest, CAT_SPEC),
        "head" | "tail" => check_posix_flags(rest, HEAD_TAIL_SPEC),
        "wc" => check_posix_flags(rest, WC_SPEC),
        "rg" => check_posix_flags(rest, RG_SPEC),
        "grep" | "egrep" | "fgrep" => check_posix_flags(rest, GREP_SPEC),
        "which" | "where" | "type" => check_posix_flags(rest, WHICH_SPEC),
        "stat" => check_posix_flags(rest, STAT_SPEC),
        "file" => check_posix_flags(rest, FILE_SPEC),
        "echo" => check_posix_flags(rest, ECHO_SPEC),
        "printf" => check_posix_flags(rest, NO_FLAGS),
        "tree" => check_posix_flags(rest, TREE_SPEC),
        "sort" => check_posix_flags(rest, SORT_SPEC),
        "uniq" => check_posix_flags(rest, UNIQ_SPEC),
        "cut" => check_posix_flags(rest, CUT_SPEC),
        "tr" => check_posix_flags(rest, TR_SPEC),
        "find" => args_chars_allowed(rest, false) && check_find_args(rest),
        "git" => args_chars_allowed(rest, false) && check_git_args(rest),
        "get-content" => {
            args_chars_allowed(rest, true)
                && check_ps_flags(rest, PS_GET_CONTENT_BOOL, PS_GET_CONTENT_VAL)
        }
        "get-childitem" => {
            args_chars_allowed(rest, true)
                && check_ps_flags(rest, PS_GET_CHILDITEM_BOOL, PS_GET_CHILDITEM_VAL)
        }
        "select-string" => {
            args_chars_allowed(rest, true)
                && check_ps_flags(rest, PS_SELECT_STRING_BOOL, PS_SELECT_STRING_VAL)
        }
        "select-object" => {
            args_chars_allowed(rest, false)
                && check_ps_flags(rest, PS_SELECT_OBJECT_BOOL, PS_SELECT_OBJECT_VAL)
        }
        "measure-object" => {
            args_chars_allowed(rest, false)
                && check_ps_flags(rest, PS_MEASURE_OBJECT_BOOL, PS_MEASURE_OBJECT_VAL)
        }
        "where-object" => {
            args_chars_allowed(rest, false) && check_ps_flags(rest, "", PS_WHERE_OBJECT_VAL)
        }
        _ => false,
    }
}

fn check_posix_flags(rest: &[&str], spec: FlagSpec) -> bool {
    if !args_chars_allowed(rest, spec.allow_win_paths) {
        return false;
    }
    let mut i = 0;
    let mut after_dd = false;
    let mut positionals = 0usize;
    while i < rest.len() {
        let tok = rest[i];
        if after_dd {
            positionals += 1;
            i += 1;
            continue;
        }
        if tok == "--" {
            after_dd = true;
            i += 1;
            continue;
        }
        if let Some(long) = tok.strip_prefix("--") {
            let (name, has_eq) = match long.split_once('=') {
                Some((n, _)) => (n, true),
                None => (long, false),
            };
            let full = format!("--{name}");
            if has_eq {
                if !has_word(spec.long_val, &full) {
                    return false;
                }
            } else if has_word(spec.long_bool, &full) {
                // Boolean or optional-value flag given without `=`.
            } else if has_word(spec.long_val, &full) {
                i += 1;
                if i >= rest.len() {
                    return false;
                }
            } else {
                return false;
            }
            i += 1;
            continue;
        }
        if tok.starts_with('-') && tok.len() > 1 {
            let cluster = &tok[1..];
            if spec.allow_numeric_dash && cluster.bytes().all(|b| b.is_ascii_digit()) {
                i += 1;
                continue;
            }
            let mut chars = cluster.chars();
            while let Some(ch) = chars.next() {
                if spec.short_bool.contains(ch) {
                    continue;
                }
                if spec.short_val.contains(ch) {
                    if chars.as_str().is_empty() {
                        i += 1;
                        if i >= rest.len() {
                            return false;
                        }
                    }
                    break;
                }
                return false;
            }
            i += 1;
            continue;
        }
        if let Some(after_slash) = tok.strip_prefix('/')
            && !after_slash.is_empty()
            && !after_slash.contains('/')
            && after_slash.as_bytes()[0].is_ascii_alphabetic()
        {
            let switch = tok.split(':').next().unwrap_or(tok).to_ascii_lowercase();
            if !has_word(spec.allow_slash_switches, &switch) {
                return false;
            }
            i += 1;
            continue;
        }
        positionals += 1;
        i += 1;
    }
    spec.max_positionals.is_none_or(|max| positionals <= max)
}

fn check_ps_flags(rest: &[&str], bool_flags: &str, val_flags: &str) -> bool {
    let mut i = 0;
    while i < rest.len() {
        let tok = rest[i];
        if tok.starts_with('-') && tok.len() > 1 {
            let (name, has_colon) = match tok.split_once(':') {
                Some((n, _)) => (n, true),
                None => (tok, false),
            };
            let lower = name.to_ascii_lowercase();
            if has_word(bool_flags, &lower) {
                i += 1;
                continue;
            }
            if has_word(val_flags, &lower) {
                if !has_colon {
                    i += 1;
                    if i >= rest.len() {
                        return false;
                    }
                }
                i += 1;
                continue;
            }
            return false;
        }
        i += 1;
    }
    true
}

fn check_find_args(rest: &[&str]) -> bool {
    let mut i = 0;
    while i < rest.len() {
        let tok = rest[i];
        if tok.starts_with('-') && tok.len() > 1 {
            if has_word(FIND_BOOL_PREDS, tok) {
                i += 1;
                continue;
            }
            if has_word(FIND_VAL_PREDS, tok) {
                i += 1;
                if i >= rest.len() {
                    return false;
                }
                i += 1;
                continue;
            }
            return false;
        }
        i += 1;
    }
    true
}

fn check_git_args(rest: &[&str]) -> bool {
    let mut i = 0;
    while i < rest.len() && rest[i].starts_with('-') {
        match rest[i] {
            "--no-pager" | "-P" | "--literal-pathspecs" | "--no-optional-locks" => i += 1,
            _ => return false,
        }
    }
    let Some(&sub) = rest.get(i) else {
        return false;
    };
    let args = &rest[i + 1..];
    match sub {
        "status" => check_posix_flags(args, GIT_STATUS_SPEC),
        "diff" => check_posix_flags(args, GIT_DIFF_SPEC),
        "log" | "show" | "shortlog" => check_posix_flags(args, GIT_LOG_SPEC),
        "ls-files" => check_posix_flags(args, GIT_LS_FILES_SPEC),
        "rev-parse" => check_posix_flags(args, GIT_REV_PARSE_SPEC),
        "branch" => check_git_branch(args),
        "grep" => check_posix_flags(args, GIT_GREP_SPEC),
        "blame" => check_posix_flags(args, GIT_BLAME_SPEC),
        "describe" => check_posix_flags(args, GIT_DESCRIBE_SPEC),
        "ls-tree" => check_posix_flags(args, GIT_LS_TREE_SPEC),
        "cat-file" => check_posix_flags(args, GIT_CAT_FILE_SPEC),
        _ => false,
    }
}

fn check_git_branch(args: &[&str]) -> bool {
    let has_list = args.iter().any(|&a| a == "--list" || a == "-l");
    let spec = FlagSpec {
        max_positionals: if has_list { None } else { Some(0) },
        ..GIT_BRANCH_SPEC
    };
    check_posix_flags(args, spec)
}
