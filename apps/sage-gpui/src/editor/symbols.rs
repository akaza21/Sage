use gpui_kit_assets::IconName;

const MAX_SYMBOLS: usize = 1_000;
const MAX_NAME_CHARS: usize = 64;

const MODIFIERS: [&str; 13] = [
    "export",
    "default",
    "declare",
    "abstract",
    "async",
    "pub",
    "unsafe",
    "public",
    "private",
    "protected",
    "static",
    "final",
    "extern",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentSymbol {
    pub name: String,
    pub kind: &'static str,
    pub line: usize,
    pub depth: usize,
}

impl DocumentSymbol {
    pub fn is_type(&self) -> bool {
        matches!(
            self.kind,
            "type" | "struct" | "enum" | "union" | "trait" | "interface" | "class"
        )
    }

    pub(super) fn icon(&self) -> IconName {
        match self.kind {
            "heading" => IconName::List,
            "const" | "static" | "let" | "var" => IconName::CircleDot,
            _ if self.is_type() => IconName::Box,
            _ => IconName::Braces,
        }
    }
}

pub fn symbol_at(symbols: &[DocumentSymbol], line: usize) -> Option<&DocumentSymbol> {
    let before = &symbols[..symbols.partition_point(|symbol| symbol.line <= line)];
    let mut found = before.last()?;
    if before.len() == MAX_SYMBOLS && found.line < line {
        return None;
    }
    while found.line != line
        && found.depth > 0
        && matches!(found.kind, "const" | "let" | "var" | "static")
        && let Some(outer) = before
            .iter()
            .rev()
            .find(|it| it.depth < found.depth && it.line < found.line)
    {
        found = outer;
    }
    Some(found)
}

type Words = &'static [(&'static str, &'static str)];

const RUST: Words = &[
    ("fn", "function"),
    ("struct", "struct"),
    ("enum", "enum"),
    ("union", "union"),
    ("trait", "trait"),
    ("impl", "impl"),
    ("mod", "module"),
    ("type", "type"),
    ("const", "const"),
    ("static", "static"),
    ("macro_rules!", "macro"),
];
const SCRIPT: Words = &[
    ("function", "function"),
    ("function*", "function"),
    ("class", "class"),
    ("interface", "interface"),
    ("enum", "enum"),
    ("type", "type"),
    ("namespace", "namespace"),
    ("const", "const"),
    ("let", "let"),
    ("var", "var"),
    ("describe", "test"),
    ("test", "test"),
    ("it", "test"),
];
const GO: Words = &[
    ("func", "function"),
    ("type", "type"),
    ("const", "const"),
    ("var", "var"),
];
const OTHER: Words = &[
    ("def", "function"),
    ("fn", "function"),
    ("func", "function"),
    ("fun", "function"),
    ("function", "function"),
    ("class", "class"),
    ("struct", "struct"),
    ("enum", "enum"),
    ("interface", "interface"),
    ("trait", "trait"),
    ("impl", "impl"),
    ("module", "module"),
    ("namespace", "namespace"),
];

pub fn document_symbols(text: &str, path: &str) -> Vec<DocumentSymbol> {
    let ending = path.rsplit_once('.').map_or("", |(_, ending)| ending);
    let ending = ending.to_ascii_lowercase();
    let words = match ending.as_str() {
        "md" | "mdx" | "markdown" => None,
        "rs" => Some(RUST),
        "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" | "vue" | "svelte" => {
            Some(SCRIPT)
        }
        "go" => Some(GO),
        _ => Some(OTHER),
    };
    let mut around: Vec<usize> = Vec::new();
    let mut in_fence = false;
    let mut symbols = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if symbols.len() == MAX_SYMBOLS {
            break;
        }
        let code = line.trim_start();
        let found = match words {
            Some(words) => {
                declaration(code, words).map(|(kind, name)| (line.len() - code.len(), kind, name))
            }
            None if code.starts_with("```") || code.starts_with("~~~") => {
                in_fence = !in_fence;
                None
            }
            None if in_fence => None,
            None => heading(code).map(|(level, name)| (level, "heading", name)),
        };
        let Some((indent, kind, name)) = found else {
            continue;
        };
        while around.last().is_some_and(|outer| *outer >= indent) {
            around.pop();
        }
        symbols.push(DocumentSymbol {
            name: name.chars().take(MAX_NAME_CHARS).collect(),
            kind,
            line: index + 1,
            depth: around.len(),
        });
        around.push(indent);
    }
    symbols
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let name = line.trim_start_matches('#');
    let level = line.len() - name.len();
    let name = name.strip_prefix(' ')?.trim().trim_end_matches('#').trim();
    ((1..=6).contains(&level) && !name.is_empty()).then_some((level, name))
}

fn declaration(line: &str, words: Words) -> Option<(&'static str, &str)> {
    let mut rest = line;
    loop {
        let end = rest.find([' ', '(', '<'])?;
        let (word, after) = rest.split_at(end);
        let known = words.iter().find(|(known, _)| *known == word);
        let name = known.and_then(|(_, kind)| Some((*kind, name_in(kind, after)?)));
        if name.is_some() {
            return name;
        }
        if !MODIFIERS.contains(&word) && !(word == "const" && after.starts_with(" fn ")) {
            return None;
        }
        rest = match after.strip_prefix('(') {
            Some(inside) => inside.split_once(')')?.1,
            None => after,
        }
        .trim_start();
    }
}

fn name_in<'a>(kind: &str, after: &'a str) -> Option<&'a str> {
    let rest = after.trim_start();
    let mut rest = rest.strip_prefix("mut ").unwrap_or(rest);
    match kind {
        "test" => {
            let quote = rest.strip_prefix('(')?.chars().next()?;
            let name = rest.get(2..)?.split(quote).next()?;
            return (matches!(quote, '"' | '\'' | '`') && !name.is_empty()).then_some(name);
        }
        "impl" => {
            if rest.starts_with('<') {
                rest = rest.split_once("> ")?.1;
            }
            let name = rest.split(" where ").next()?.trim_end_matches('{').trim();
            return (!name.is_empty()).then_some(name);
        }
        _ => {}
    }
    if kind == "function" && rest.starts_with('(') {
        rest = rest.split_once(')')?.1.trim_start();
    }
    let end = rest.find(|letter: char| !letter.is_alphanumeric() && !matches!(letter, '_' | '$'));
    let name = &rest[..end.unwrap_or(rest.len())];
    (!name.is_empty() && name != "fn").then_some(name)
}
