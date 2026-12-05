/// Strips harmless stderr/null redirections (`2>&1`, `2>/dev/null`, `2>NUL`,
/// `>/dev/null`) and unwraps outer shell wrappers (`bash -lc "..."`, `cmd /c ...`,
/// `powershell -Command "..."`) before checking each pipeline segment.
fn unwrap_shell_command(command: &str) -> String {
    let mut current = command.trim();
    for _ in 0..3 {
        let stripped = current
            .strip_prefix("bash -lc ")
            .or_else(|| current.strip_prefix("bash -c "))
            .or_else(|| current.strip_prefix("sh -lc "))
            .or_else(|| current.strip_prefix("sh -c "))
            .or_else(|| current.strip_prefix("cmd /c "))
            .or_else(|| current.strip_prefix("cmd /C "))
            .or_else(|| current.strip_prefix("powershell -Command "))
            .or_else(|| current.strip_prefix("powershell -NoProfile -Command "))
            .or_else(|| current.strip_prefix("pwsh -Command "))
            .or_else(|| current.strip_prefix("pwsh -NoProfile -Command "));
        let Some(inner) = stripped else { break };
        let inner = inner.trim();
        current = if (inner.starts_with('"') && inner.ends_with('"') && inner.len() >= 2)
            || (inner.starts_with('\'') && inner.ends_with('\'') && inner.len() >= 2)
        {
            &inner[1..inner.len() - 1]
        } else {
            inner
        };
    }
    current
        .replace("2>&1", " ")
        .replace("2>/dev/null", " ")
        .replace("2> /dev/null", " ")
        .replace(">/dev/null", " ")
        .replace("2>NUL", " ")
        .replace("2>nul", " ")
        .replace("2>$null", " ")
}

/// Conservative classifier for shell commands: defaults to `true` (may mutate)
/// and returns `false` only when every pipeline/chain segment is a known
/// read-only inspection command without redirection or mutating operators.
pub(super) fn shell_command_may_mutate(command: &str) -> bool {
    let cleaned = unwrap_shell_command(command);
    let trimmed = cleaned.trim();
    if trimmed.is_empty()
        || trimmed.contains('>')
        || trimmed.contains('`')
        || trimmed.contains("$(")
        || trimmed.contains('\n')
    {
        return true;
    }
    for segment in trimmed.split(['|', ';', '&']) {
        let seg = segment.trim();
        if seg.is_empty() {
            continue;
        }
        let mut words = seg.split_whitespace();
        let Some(mut first) = words.next() else {
            continue;
        };
        if matches!(first, "command" | "env") {
            let Some(next) = words.next() else {
                continue;
            };
            first = next;
        }
        let bin = first
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(first)
            .trim_end_matches(".exe")
            .to_ascii_lowercase();
        let rest: Vec<&str> = words.collect();
        let read_only = match bin.as_str() {
            "ls" | "dir" | "pwd" | "cat" | "head" | "tail" | "wc" | "rg" | "grep" | "egrep"
            | "fgrep" | "which" | "where" | "type" | "stat" | "file" | "echo" | "printf"
            | "tree" | "sort" | "uniq" | "cut" | "tr" | "awk" | "get-content" | "get-childitem"
            | "select-string" | "measure-object" | "select-object" | "where-object" => true,
            "find" => !rest
                .iter()
                .any(|w| matches!(*w, "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir")),
            "sed" => !rest
                .iter()
                .any(|w| *w == "-i" || w.starts_with("-i") || *w == "--in-place"),
            "git" => {
                matches!(
                    rest.first().copied(),
                    Some(
                        "status"
                            | "diff"
                            | "log"
                            | "show"
                            | "ls-files"
                            | "rev-parse"
                            | "branch"
                            | "grep"
                            | "blame"
                            | "describe"
                            | "shortlog"
                            | "ls-tree"
                            | "cat-file"
                    )
                ) && !rest
                    .iter()
                    .any(|w| matches!(*w, "-d" | "-D" | "-m" | "-M" | "--delete" | "--move"))
            }
            _ => false,
        };
        if !read_only {
            return true;
        }
    }
    false
}
