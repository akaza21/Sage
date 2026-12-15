//! Shared fail-closed read-only shell command classifier used by both `sage-acp-runtime`
//! (`edit_scope`) and harness bindings (`sage-binding-codex` explore classification) (`Z1`/`W1`).
//!
//! Security model: strict verb + flag + argument-shape allow-list. Any unknown verb, unknown flag,
//! output-file positional shape, redirection, subshell, script block, or unclosed quote fails
//! closed (`shell_command_may_mutate == true`). `sed` and `awk` are never admitted.

#[path = "shell_classify_parse.rs"]
mod parse;
#[path = "shell_classify_specs.rs"]
mod specs;

pub use parse::unwrap_shell_command;
use parse::{split_segments_quote_aware, tokenize_segment};
use specs::*;

const NO_FLAGS: FlagSpec = FlagSpec {
    short_bool: "",
    short_val: "",
    long_bool: "",
    long_val: "",
    allow_numeric_dash: false,
    allow_slash_switches: "",
    max_positionals: None,
};

fn has_word(table: &str, needle: &str) -> bool {
    table.split_whitespace().any(|w| w == needle)
}

/// Returns `true` unless every command segment in `command` is proven strictly read-only.
/// Fails closed on redirection, subshells, script blocks, multiline/NUL input, unclosed quotes,
/// unknown verbs, unknown flags, and output-file argument shapes.
pub fn shell_command_may_mutate(command: &str) -> bool {
    let cleaned = unwrap_shell_command(command);
    let trimmed = cleaned.trim();
    if trimmed.is_empty()
        || trimmed.contains(['>', '<', '`', '(', ')', '{', '}', '\n', '\r', '\0'])
        || trimmed.contains("$(")
    {
        return true;
    }
    let Some(segments) = split_segments_quote_aware(trimmed) else {
        return true;
    };
    if segments.is_empty() {
        return true;
    }
    for seg in segments {
        let Some(tokens) = tokenize_segment(&seg) else {
            return true;
        };
        if tokens.is_empty() {
            continue;
        }
        let mut slice = tokens.as_slice();
        if slice[0] == "command" {
            slice = &slice[1..];
            if slice.is_empty() || slice[0].starts_with('-') {
                return true;
            }
        }
        if !segment_is_read_only(&slice[0], &slice[1..]) {
            return true;
        }
    }
    false
}

fn segment_is_read_only(first: &str, rest: &[String]) -> bool {
    let bin = first
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(first)
        .trim_end_matches(".exe")
        .trim_end_matches(".EXE")
        .to_ascii_lowercase();
    match bin.as_str() {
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
        "find" => check_find_args(rest),
        "git" => check_git_args(rest),
        "get-content" => check_ps_flags(rest, PS_GET_CONTENT_BOOL, PS_GET_CONTENT_VAL),
        "get-childitem" => check_ps_flags(rest, PS_GET_CHILDITEM_BOOL, PS_GET_CHILDITEM_VAL),
        "select-string" => check_ps_flags(rest, PS_SELECT_STRING_BOOL, PS_SELECT_STRING_VAL),
        "select-object" => check_ps_flags(rest, PS_SELECT_OBJECT_BOOL, PS_SELECT_OBJECT_VAL),
        "measure-object" => check_ps_flags(rest, PS_MEASURE_OBJECT_BOOL, PS_MEASURE_OBJECT_VAL),
        "where-object" => check_ps_flags(rest, "", PS_WHERE_OBJECT_VAL),
        _ => false,
    }
}

fn check_posix_flags(rest: &[String], spec: FlagSpec) -> bool {
    let mut i = 0;
    let mut after_dd = false;
    let mut positionals = 0usize;
    while i < rest.len() {
        let tok = &rest[i];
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
        if tok.starts_with('/') && tok.len() >= 2 {
            let switch = tok.split(':').next().unwrap_or(tok).to_ascii_lowercase();
            let looks_windows_switch =
                switch.len() == 2 && switch.as_bytes()[1].is_ascii_alphabetic();
            if looks_windows_switch {
                if !has_word(spec.allow_slash_switches, &switch) {
                    return false;
                }
                i += 1;
                continue;
            }
        }
        positionals += 1;
        i += 1;
    }
    spec.max_positionals.is_none_or(|max| positionals <= max)
}

fn check_ps_flags(rest: &[String], bool_flags: &str, val_flags: &str) -> bool {
    let mut i = 0;
    while i < rest.len() {
        let tok = &rest[i];
        if tok.starts_with('-') && tok.len() > 1 {
            let (name, has_colon) = match tok.split_once(':') {
                Some((n, _)) => (n, true),
                None => (tok.as_str(), false),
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

fn check_find_args(rest: &[String]) -> bool {
    let mut i = 0;
    while i < rest.len() {
        let tok = &rest[i];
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

fn check_git_args(rest: &[String]) -> bool {
    let mut i = 0;
    while i < rest.len() && rest[i].starts_with('-') {
        let tok = &rest[i];
        match tok.as_str() {
            "--no-pager" | "-P" | "--literal-pathspecs" | "--no-optional-locks" => i += 1,
            "-C" | "--git-dir" | "--work-tree" => {
                i += 2;
                if i > rest.len() {
                    return false;
                }
            }
            _ if tok.starts_with("--git-dir=") || tok.starts_with("--work-tree=") => i += 1,
            _ => return false,
        }
    }
    let Some(sub) = rest.get(i).map(String::as_str) else {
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

fn check_git_branch(args: &[String]) -> bool {
    let has_list = args.iter().any(|a| a == "--list" || a == "-l");
    let spec = FlagSpec {
        max_positionals: if has_list { None } else { Some(0) },
        ..GIT_BRANCH_SPEC
    };
    check_posix_flags(args, spec)
}
