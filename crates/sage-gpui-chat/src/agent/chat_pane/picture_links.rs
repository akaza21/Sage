//! Gives every picture of an answer its name as a link, which stays when the picture can't be shown.

/// `line` with the name of each picture behind it, or `None` when it holds no picture.
pub(super) fn name_pictures(line: &str) -> Option<String> {
    let mut rest = line;
    let mut named = String::new();
    let mut code_marks = 0;
    while let Some(at) = rest.find("![") {
        let (before, from_picture) = rest.split_at(at);
        code_marks += before.matches('`').count();
        let written = !before.ends_with('\\') && code_marks % 2 == 0;
        let picture = written.then(|| split_picture(from_picture)).flatten();
        named.push_str(before);
        let Some((alt, target, after)) = picture else {
            named.push_str("![");
            rest = &from_picture[2..];
            continue;
        };
        named.push_str(&from_picture[..from_picture.len() - after.len()]);
        let name = picture_name(alt, target);
        if before.ends_with('[') {
            named.push_str(&format!(" {name}"));
        } else if !target.starts_with("data:") {
            named.push_str(&format!(" [{name}]({target})"));
        }
        rest = after;
    }
    (!named.is_empty()).then(|| named + rest)
}

fn split_picture(text: &str) -> Option<(&str, &str, &str)> {
    let (alt, rest) = text.strip_prefix("![")?.split_once("](")?;
    let mut depth = 1;
    let end = rest.find(|c| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        depth == 0
    })?;
    Some((alt, &rest[..end], &rest[end + 1..]))
}

fn picture_name<'a>(alt: &'a str, target: &'a str) -> &'a str {
    let path = target.split(['"', '?', '#']).next().unwrap_or(target);
    let file = path
        .trim()
        .trim_matches(['<', '>'])
        .rsplit(['/', '\\'])
        .next();
    match alt.trim() {
        "" => file.filter(|file| !file.is_empty()).unwrap_or("Picture"),
        alt => alt,
    }
}
