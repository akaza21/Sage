const ATTACHED_FILE: &str = "[Attachment: ";

pub fn attached_file_part(label: &str, kind: &str, content: &str) -> String {
    let ticks = content.split(|c| c != '`').map(str::len).max();
    let fence = "`".repeat(ticks.unwrap_or_default().max(2) + 1);
    let content = content.trim_end_matches('\n');
    format!("{ATTACHED_FILE}{label} ({kind})]\n{fence}\n{content}\n{fence}")
}

/// Takes the files that `attached_file_part` wrote into a message out of it again.
pub fn split_attached_files(text: &str) -> (String, Vec<String>) {
    let (mut own, mut files) = (Vec::new(), Vec::new());
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let mut rest = lines.clone();
        let file = line
            .strip_prefix(ATTACHED_FILE)
            .and_then(|line| line.rsplit_once(" ("))
            .filter(|_| {
                rest.next().is_some_and(|fence| {
                    fence.len() > 2
                        && fence.bytes().all(|byte| byte == b'`')
                        && rest.any(|line| line == fence)
                })
            });
        if let Some((label, _)) = file {
            files.push(label.to_owned());
            lines = rest;
        } else {
            own.push(line);
        }
    }
    if files.is_empty() {
        return (text.to_owned(), files);
    }
    (own.join("\n").trim_end().to_owned(), files)
}

/// Keeps only the names of attached files. Messages from before the fence do not
/// show where a file ends, so everything after such a name is left out.
pub fn without_attached_content(text: &str) -> String {
    let (mut kept, files) = split_attached_files(text);
    let unfenced = kept
        .match_indices(ATTACHED_FILE)
        .map(|(at, _)| at)
        .find(|at| *at == 0 || kept[..*at].ends_with('\n'));
    if let Some(at) = unfenced {
        let name = kept[at..].lines().next().map_or(0, str::len);
        kept.truncate(at + name);
        kept.push_str("\n[…]");
    }
    for file in files {
        kept.push_str(&format!("\n{ATTACHED_FILE}{file}]"));
    }
    kept
}
