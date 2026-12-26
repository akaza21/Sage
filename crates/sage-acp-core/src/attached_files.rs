const ATTACHED_FILE: &str = "[Attachment: ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttachedFile<'a> {
    pub label: &'a str,
    pub kind: &'a str,
    pub content: &'a str,
}

pub fn attached_file_part(label: &str, kind: &str, content: &str) -> String {
    let ticks = content.split(|c| c != '`').map(str::len).max();
    let fence = "`".repeat(ticks.unwrap_or_default().max(2) + 1);
    let content = content.trim_end_matches('\n');
    format!("{ATTACHED_FILE}{label} ({kind})]\n{fence}\n{content}\n{fence}")
}

/// Takes the files that `attached_file_part` wrote into a message out of it again.
pub fn split_attached_files(text: &str) -> (String, Vec<AttachedFile<'_>>) {
    let (mut own, mut files) = (String::new(), Vec::new());
    let mut rest = text;
    while !rest.is_empty() {
        if let Some((file, after)) = leading_file(rest) {
            files.push(file);
            rest = after;
        } else {
            let end = rest.find('\n').map_or(rest.len(), |at| at + 1);
            own.push_str(&rest[..end]);
            rest = &rest[end..];
        }
    }
    if !files.is_empty() {
        own.truncate(own.trim_end().len());
    }
    (own, files)
}

fn leading_file(text: &str) -> Option<(AttachedFile<'_>, &str)> {
    let (name, rest) = text.strip_prefix(ATTACHED_FILE)?.split_once('\n')?;
    let (label, kind) = name.strip_suffix(")]")?.rsplit_once(" (")?;
    let fence = &rest[..rest.find(|c| c != '`')?];
    let content = rest[fence.len()..].strip_prefix('\n')?;
    if fence.len() < 3 {
        return None;
    }
    let end = format!("\n{fence}");
    content.match_indices(&end).find_map(|(at, _)| {
        let after = &content[at + end.len()..];
        let after = match after.strip_prefix('\n') {
            None if !after.is_empty() => return None,
            after => after.unwrap_or_default(),
        };
        let content = &content[..at];
        Some((
            AttachedFile {
                label,
                kind,
                content,
            },
            after,
        ))
    })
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
        kept.push_str(&format!("\n{ATTACHED_FILE}{}]", file.label));
    }
    kept
}
