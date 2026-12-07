pub(crate) fn handler_bodies(manifest_dir: &std::path::Path) -> Result<String, String> {
    let mut files = std::fs::read_dir(manifest_dir.join("src/commands/ipc"))
        .map_err(|error| format!("read active Sage command registry: {error}"))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("read active Sage command registry: {error}"))?;
    files.sort();
    let mut bodies = String::new();
    for file in files {
        let source = std::fs::read_to_string(&file)
            .map_err(|error| format!("read {}: {error}", file.display()))?;
        let body = source
            .split_once("[$($commands)*")
            .ok_or_else(|| format!("{} must extend the Sage command list", file.display()))?
            .1
            .split_once("] $($rest)*)")
            .ok_or_else(|| format!("{} must close its Sage command list", file.display()))?
            .0;
        bodies.push_str(body);
    }
    Ok(bodies)
}

pub(crate) fn commands_from_checkout(
    manifest_dir: &std::path::Path,
) -> Result<Vec<String>, String> {
    let bodies = handler_bodies(manifest_dir)?;
    parse_handler_body(&bodies).map(|commands| commands.into_iter().map(str::to_owned).collect())
}

pub(crate) fn parse_handler_body(body: &str) -> Result<Vec<&str>, String> {
    let mut commands = Vec::new();
    for line in body.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line.starts_with("#[") {
            let remainder = line
                .split_once(']')
                .ok_or_else(|| format!("unterminated command attribute: {line}"))?
                .1;
            if !remainder.trim().is_empty() {
                return Err(format!(
                    "command attribute must occupy its own line: {line}"
                ));
            }
            continue;
        }
        let path = line.trim_end_matches(',');
        if path.is_empty()
            || !path.split("::").all(|segment| {
                !segment.is_empty()
                    && segment
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                    && !segment.as_bytes()[0].is_ascii_digit()
            })
        {
            return Err(format!("invalid Sage command path: {line}"));
        }
        let command = path.rsplit("::").next().expect("nonempty path");
        if commands.contains(&command) {
            return Err(format!("duplicate Sage command: {command}"));
        }
        commands.push(command);
    }
    if commands.is_empty() {
        return Err("Sage command list cannot be empty".into());
    }
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reused_build_script_reads_commands_from_the_active_checkout() {
        let root =
            std::env::temp_dir().join(format!("sage-command-manifest-{}", std::process::id()));
        let first = root.join("main");
        let second = root.join("agent");
        for checkout in [&first, &second] {
            std::fs::create_dir_all(checkout.join("src/commands/ipc")).unwrap();
        }
        let area = |commands: &str| {
            format!(
                "macro_rules! x {{\n        $next!([$($commands)*\n{commands},\n        ] $($rest)*)\n}}\n"
            )
        };
        let chat = area("crate::commands::chat::rename_chat");
        std::fs::write(first.join("src/commands/ipc/chat.rs"), &chat).unwrap();
        std::fs::write(second.join("src/commands/ipc/chat.rs"), &chat).unwrap();
        std::fs::write(
            second.join("src/commands/ipc/acp.rs"),
            area("crate::commands::acp::turn_workspace::get_acp_turn_workspace_changes"),
        )
        .unwrap();
        assert_eq!(commands_from_checkout(&first).unwrap(), ["rename_chat"]);
        assert_eq!(
            commands_from_checkout(&second).unwrap(),
            ["get_acp_turn_workspace_changes", "rename_chat"]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn same_line_cfg_command_is_rejected_not_silently_omitted() {
        assert!(parse_handler_body("#[cfg(windows)] browser::browser_open,").is_err());
    }

    #[test]
    fn separate_cfg_line_retains_the_command() {
        assert_eq!(
            parse_handler_body("#[cfg(windows)]\nbrowser::browser_open,").unwrap(),
            vec!["browser_open"]
        );
    }
}
