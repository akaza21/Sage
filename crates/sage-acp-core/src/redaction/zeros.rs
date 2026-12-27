use std::borrow::Cow;

/// The text without its zero characters. One between the single characters of
/// UTF-16 text is dropped, so a secret in it reads as one word. Any other
/// separates words, as in `git -z`, and becomes a space, so a secret keeps the
/// start that names it. U+0001 stands for a zero where text cannot hold one.
pub fn without_zeros(input: &str) -> Cow<'_, str> {
    if !input.contains(is_zero) {
        return Cow::Borrowed(input);
    }
    let mut shown = String::with_capacity(input.len());
    let (mut two_before, mut before) = (None, None);
    let mut rest = input.chars();
    while let Some(character) = rest.next() {
        if !is_zero(character) {
            shown.push(character);
        } else if !pads(two_before, rest.clone().nth(1)) {
            shown.push(' ');
        }
        (two_before, before) = (before, Some(character));
    }
    Cow::Owned(shown)
}

fn pads(two_before: Option<char>, two_after: Option<char>) -> bool {
    let after_zero = two_after.is_some_and(is_zero);
    match two_before {
        Some(before) if is_zero(before) => {
            after_zero || !two_after.is_some_and(|after| after.is_ascii_alphanumeric())
        }
        before => after_zero && !before.is_some_and(|before| before.is_ascii_alphanumeric()),
    }
}

fn is_zero(character: char) -> bool {
    matches!(character, '\0' | '\u{1}')
}
