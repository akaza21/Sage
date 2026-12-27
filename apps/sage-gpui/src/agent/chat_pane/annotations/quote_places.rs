use std::ops::Range;

const MAX_LINKED_QUOTE_BYTES: usize = 400;

pub(super) struct QuotePlace {
    pub range: Range<usize>,
    pub linkable: Vec<Range<usize>>,
    pub is_plain: bool,
}

/// Where a text shown in `parts` has `quote`: the part and the place in it. The order is the one
/// of the whole text, so first the plain places of every part and then the others.
pub(crate) fn places_in_parts<T: AsRef<str>>(parts: &[T], quote: &str) -> Vec<(usize, usize)> {
    let mut places = Vec::new();
    for (part, text) in parts.iter().enumerate() {
        let here = quote_places(text.as_ref(), quote).into_iter().enumerate();
        places.extend(here.map(|(nth, place)| (!place.is_plain, part, nth)));
    }
    places.sort_unstable();
    places
        .into_iter()
        .map(|(_, part, nth)| (part, nth))
        .collect()
}

/// Every place where `source` shows `quote`: first those in plain prose, then those with
/// formatting, code or a link in them. Saved comments count in this order.
pub(super) fn quote_places(source: &str, quote: &str) -> Vec<QuotePlace> {
    let quote = quote.trim();
    if quote.is_empty() || quote.len() > source.len() {
        return Vec::new();
    }
    let can_link = is_linkable(quote);
    let prose = prose_lines(source);
    let is_prose = |part: &Range<usize>| {
        let line = prose.iter().find(|line| line.contains(&part.start));
        line.is_some_and(|line| closes_what_it_opens(&source[line.start..part.start]))
    };
    let place = |parts: Vec<Range<usize>>| {
        let range = parts[0].start..parts[parts.len() - 1].end;
        let linkable = parts.into_iter().filter(|part| can_link && is_prose(part));
        let linkable = linkable.collect();
        QuotePlace {
            range,
            linkable,
            is_plain: false,
        }
    };
    let written = source.match_indices(quote);
    let written = written.map(|(at, _)| place(std::iter::once(at..at + quote.len()).collect()));
    let (mut places, mut others): (Vec<_>, Vec<_>) =
        written.partition(|place| !can_link || !place.linkable.is_empty());
    for place in &mut places {
        place.is_plain = true;
    }
    let (shown, written_at) = shown_text(source);
    for (at, _) in shown.match_indices(quote) {
        let mut parts: Vec<Range<usize>> = Vec::new();
        for char_at in &written_at[at..at + quote.len()] {
            match parts.last_mut() {
                Some(last) if char_at.start <= last.end => last.end = char_at.end,
                _ => parts.push(char_at.clone()),
            }
        }
        let shown = place(parts);
        let known = places
            .iter()
            .chain(&others)
            .map(|known| known.range.clone());
        if is_free(&shown.range, known) {
            others.push(shown);
        }
    }
    others.sort_by_key(|place| place.range.start);
    places.append(&mut others);
    places
}

fn prose_lines(source: &str) -> Vec<Range<usize>> {
    let (mut in_fence, mut offset, mut lines) = (false, 0, Vec::new());
    for line in source.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
        } else if !in_fence
            && !trimmed.starts_with('<')
            && !line.starts_with(['\t'])
            && !line.starts_with("    ")
        {
            lines.push(start..offset);
        }
    }
    lines
}

fn closes_what_it_opens(before: &str) -> bool {
    let count = |c| before.matches(c).count();
    let pairs = [('[', ']'), ('(', ')'), ('<', '>')];
    count('`') % 2 == 0
        && pairs
            .iter()
            .all(|&(open, close)| count(open) == count(close))
}

/// `source` without its inline markup, and for each byte where its character is written.
fn shown_text(source: &str) -> (String, Vec<Range<usize>>) {
    let (mut shown, mut written_at) = (String::with_capacity(source.len()), Vec::new());
    let (mut in_code, mut last, mut at) = (false, ' ', 0);
    while let Some(c) = source[at..].chars().next() {
        let after = &source[at + c.len_utf8()..];
        let next = after.chars().next().unwrap_or(' ');
        let mut taken = c.len_utf8();
        let mut show = Some(c);
        match c {
            '`' => (in_code, show) = (!in_code, None),
            _ if in_code => {}
            '\\' if next.is_ascii_punctuation() => (taken, show) = (2, Some(next)),
            '*' => show = None,
            '~' if next == '~' || last == '~' => show = None,
            '_' if !(last.is_alphanumeric() && next.is_alphanumeric()) => show = None,
            '[' if after.lines().next().is_some_and(|line| line.contains("](")) => show = None,
            ']' if next == '(' => {
                show = None;
                taken += after.find([')', '\n']).map_or(0, |end| end + 1);
            }
            _ => {}
        }
        if let Some(c) = show {
            shown.push(c);
            written_at.resize(shown.len(), at..at + taken);
        }
        (last, at) = (c, at + taken);
    }
    (shown, written_at)
}

pub(super) fn is_free(range: &Range<usize>, mut taken: impl Iterator<Item = Range<usize>>) -> bool {
    taken.all(|other| range.end <= other.start || range.start >= other.end)
}

fn is_linkable(quote: &str) -> bool {
    !quote.is_empty()
        && quote.len() <= MAX_LINKED_QUOTE_BYTES
        && !quote.contains(|c| "\n\r[]()`<>\\|".contains(c))
}
