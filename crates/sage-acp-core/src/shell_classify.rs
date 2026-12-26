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
    s.bytes()
        .all(|b| matches!(b, 0x20..0x7f) && !b"'\"`*?[]$;&|<>^(){}~%!".contains(&b))
}

/// Bare verb name with no path separators (`/`, `\`) and no extension (`.`).
fn is_bare_verb(tok: &str) -> bool {
    !tok.is_empty() && tok.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Validates verb-specific path characters across argument tokens: rejects forward-slash and
/// backslash UNC sequences (`//`, `\\`) anywhere in a token (including after `=`/`:`/short flags),
/// and admits a single backslash ONLY on Windows-path verbs between safe path bytes.
fn args_chars_allowed(rest: &[&str], allow_win_paths: bool) -> bool {
    rest.iter().all(|tok| {
        if tok.contains("//") || tok.contains("\\\\") {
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
                let prev_ok =
                    prev.is_ascii_alphanumeric() || matches!(prev, b'.' | b'_' | b'-' | b':');
                let next_ok = next.is_ascii_alphanumeric() || matches!(next, b'.' | b'_' | b'-');
                if !prev_ok || !next_ok {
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
    let spec = match first.to_ascii_lowercase().as_str() {
        "ls" => LS_SPEC,
        "dir" => DIR_SPEC,
        "pwd" => PWD_SPEC,
        "cat" => CAT_SPEC,
        "head" | "tail" => HEAD_TAIL_SPEC,
        "wc" => WC_SPEC,
        "rg" => RG_SPEC,
        "grep" | "egrep" | "fgrep" => GREP_SPEC,
        "which" | "where" | "type" => WHICH_SPEC,
        "stat" => STAT_SPEC,
        "file" => FILE_SPEC,
        "echo" => ECHO_SPEC,
        "printf" => NO_FLAGS,
        "tree" => TREE_SPEC,
        "sort" => SORT_SPEC,
        "uniq" => UNIQ_SPEC,
        "cut" => CUT_SPEC,
        "tr" => TR_SPEC,
        "find" => {
            return args_chars_allowed(rest, false)
                && check_word_flags(rest, FIND_BOOL_PREDS, FIND_VAL_PREDS, |flag| {
                    (flag.to_owned(), false)
                });
        }
        "git" => return args_chars_allowed(rest, false) && check_git_args(rest),
        verb => return check_powershell(verb, rest),
    };
    check_posix_flags(rest, spec)
}

fn check_posix_flags(rest: &[&str], spec: FlagSpec) -> bool {
    if !args_chars_allowed(rest, spec.allow_win_paths) {
        return false;
    }
    let mut tokens = rest.iter();
    let mut positionals = 0usize;
    while let Some(&tok) = tokens.next() {
        if tok == "--" {
            positionals += tokens.len();
            break;
        }
        let allowed = if tok.starts_with("--") {
            match tok.split_once('=') {
                Some((name, _)) => has_word(spec.long_val, name),
                None => {
                    has_word(spec.long_bool, tok)
                        || (has_word(spec.long_val, tok) && tokens.next().is_some())
                }
            }
        } else if let Some(cluster) = tok.strip_prefix('-').filter(|flags| !flags.is_empty()) {
            let numeric = spec.allow_numeric_dash && cluster.bytes().all(|b| b.is_ascii_digit());
            let mut flags = cluster
                .trim_start_matches(|ch| spec.short_bool.contains(ch))
                .chars();
            numeric
                || flags.next().is_none_or(|ch| {
                    spec.short_val.contains(ch)
                        && (!flags.as_str().is_empty() || tokens.next().is_some())
                })
        } else if tok.strip_prefix('/').is_some_and(|switch| {
            switch.starts_with(|ch: char| ch.is_ascii_alphabetic()) && !switch.contains('/')
        }) {
            let switch = tok.split(':').next().unwrap_or(tok).to_ascii_lowercase();
            has_word(spec.allow_slash_switches, &switch)
        } else {
            positionals += 1;
            true
        };
        if !allowed {
            return false;
        }
    }
    spec.max_positionals.is_none_or(|max| positionals <= max)
}

fn check_powershell(verb: &str, rest: &[&str]) -> bool {
    let (win_paths, bool_flags, val_flags) = match verb {
        "get-content" => (true, PS_GET_CONTENT_BOOL, PS_GET_CONTENT_VAL),
        "get-childitem" => (true, PS_GET_CHILDITEM_BOOL, PS_GET_CHILDITEM_VAL),
        "select-string" => (true, PS_SELECT_STRING_BOOL, PS_SELECT_STRING_VAL),
        "select-object" => (false, PS_SELECT_OBJECT_BOOL, PS_SELECT_OBJECT_VAL),
        "measure-object" => (false, PS_MEASURE_OBJECT_BOOL, PS_MEASURE_OBJECT_VAL),
        "where-object" => (false, "", PS_WHERE_OBJECT_VAL),
        _ => return false,
    };
    args_chars_allowed(rest, win_paths)
        && check_word_flags(rest, bool_flags, val_flags, |flag| {
            let name = flag.split(':').next().unwrap_or(flag);
            (name.to_ascii_lowercase(), name.len() < flag.len())
        })
}

fn check_word_flags(
    rest: &[&str],
    bool_flags: &str,
    val_flags: &str,
    name_and_attached_value: fn(&str) -> (String, bool),
) -> bool {
    let mut tokens = rest.iter();
    while let Some(tok) = tokens.next() {
        if tok.len() == 1 || !tok.starts_with('-') {
            continue;
        }
        let (name, has_value) = name_and_attached_value(tok);
        let allowed = has_word(bool_flags, &name)
            || (has_word(val_flags, &name) && (has_value || tokens.next().is_some()));
        if !allowed {
            return false;
        }
    }
    true
}

fn check_git_args(rest: &[&str]) -> bool {
    let mut rest = rest;
    while let Some((
        &("--no-pager" | "-P" | "--literal-pathspecs" | "--no-optional-locks"),
        after,
    )) = rest.split_first()
    {
        rest = after;
    }
    let Some((&sub, args)) = rest.split_first() else {
        return false;
    };
    let spec = match sub {
        "status" => GIT_STATUS_SPEC,
        "diff" => GIT_DIFF_SPEC,
        "log" | "show" | "shortlog" => GIT_LOG_SPEC,
        "ls-files" => GIT_LS_FILES_SPEC,
        "rev-parse" => GIT_REV_PARSE_SPEC,
        "branch" if args.iter().any(|arg| matches!(*arg, "--list" | "-l")) => FlagSpec {
            max_positionals: None,
            ..GIT_BRANCH_SPEC
        },
        "branch" => GIT_BRANCH_SPEC,
        "grep" => GIT_GREP_SPEC,
        "blame" => GIT_BLAME_SPEC,
        "describe" => GIT_DESCRIBE_SPEC,
        "ls-tree" => GIT_LS_TREE_SPEC,
        "cat-file" => GIT_CAT_FILE_SPEC,
        _ => return false,
    };
    check_posix_flags(args, spec)
}
