const LONGEST_TEXT_CHARS: usize = 16_384;

pub fn pending_file_action(label: &str) -> Option<String> {
    [
        ("Edited ", "Edit "),
        ("Created ", "Create "),
        ("Deleted ", "Delete "),
    ]
    .into_iter()
    .find_map(|(done, ask)| label.strip_prefix(done).map(|path| format!("{ask}{path}?")))
}

pub fn text_under_label(label: &str, text: &str, fits: impl Fn(&str) -> bool) -> String {
    let mut limit = LONGEST_TEXT_CHARS;
    while limit > 0 && !text.is_empty() {
        let mut shown = format!("{label}\n\n");
        shown.extend(text.chars().take(limit));
        if text.chars().nth(limit).is_some() {
            shown.push('…');
        }
        if fits(&shown) {
            return shown;
        }
        limit /= 2;
    }
    label.to_owned()
}
