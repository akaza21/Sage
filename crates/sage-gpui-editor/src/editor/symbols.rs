#[path = "lsp_bridge.rs"]
pub(crate) mod lsp_bridge;

use std::time::Duration;

use gpui_component::Rope;
use gpui_component::highlighter::{LanguageRegistry, SyntaxHighlighter};
use gpui_kit_assets::IconName;
use lsp_types::{DocumentSymbolResponse, SymbolKind};

pub const MAX_SYMBOLS: usize = 1_000;
pub const MAX_SYMBOL_INPUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_NAME_CHARS: usize = 64;
const TS_PARSE_BUDGET: Duration = Duration::from_millis(200);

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
    let before = &symbols[..symbols.partition_point(|s| s.line <= line)];
    let mut found = before.last()?;
    if before.len() == MAX_SYMBOLS && found.line < line {
        return None;
    }
    while found.line != line
        && found.depth > 0
        && matches!(found.kind, "const" | "let" | "var" | "static")
    {
        let Some(outer) = before
            .iter()
            .rev()
            .find(|it| it.depth < found.depth && it.line < found.line)
        else {
            break;
        };
        found = outer;
    }
    Some(found)
}

pub fn symbols_from_lsp(response: DocumentSymbolResponse) -> Vec<DocumentSymbol> {
    let mut out = Vec::new();
    match response {
        DocumentSymbolResponse::Nested(items) => flatten_lsp_symbols(&items, 0, &mut out),
        DocumentSymbolResponse::Flat(mut items) => {
            items.sort_by_key(|s| {
                (
                    s.location.range.start.line,
                    s.location.range.start.character,
                )
            });
            for i in items.into_iter().take(MAX_SYMBOLS) {
                let line = i.location.range.start.line as usize + 1;
                out.push(DocumentSymbol {
                    name: trunc(&i.name),
                    kind: lsp_kind(i.kind),
                    line,
                    depth: 0,
                });
            }
        }
    }
    out
}

fn flatten_lsp_symbols(
    items: &[lsp_types::DocumentSymbol],
    depth: usize,
    out: &mut Vec<DocumentSymbol>,
) {
    let mut sorted: Vec<_> = items.iter().collect();
    sorted.sort_by_key(|s| {
        (
            s.selection_range.start.line,
            s.selection_range.start.character,
        )
    });
    for i in sorted {
        if out.len() >= MAX_SYMBOLS {
            break;
        }
        let line = i.selection_range.start.line as usize + 1;
        out.push(DocumentSymbol {
            name: trunc(&i.name),
            kind: lsp_kind(i.kind),
            line,
            depth,
        });
        if let Some(ch) = &i.children {
            flatten_lsp_symbols(ch, depth + 1, out);
        }
    }
}

fn lsp_kind(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::FUNCTION | SymbolKind::METHOD | SymbolKind::CONSTRUCTOR => "function",
        SymbolKind::STRUCT => "struct",
        SymbolKind::ENUM | SymbolKind::ENUM_MEMBER => "enum",
        SymbolKind::INTERFACE => "interface",
        SymbolKind::CLASS => "class",
        SymbolKind::MODULE => "module",
        SymbolKind::NAMESPACE | SymbolKind::PACKAGE => "namespace",
        SymbolKind::TYPE_PARAMETER => "type",
        SymbolKind::CONSTANT => "const",
        SymbolKind::VARIABLE | SymbolKind::PROPERTY | SymbolKind::FIELD => "var",
        _ => "symbol",
    }
}

pub fn document_symbols(text: &str, path: &str) -> Vec<DocumentSymbol> {
    if text.is_empty() || text.len() > MAX_SYMBOL_INPUT_BYTES {
        return Vec::new();
    }
    let ext = path
        .rsplit_once('.')
        .map_or("", |(_, e)| e)
        .to_ascii_lowercase();
    if let Some(lang) = ts_lang(&ext)
        && LanguageRegistry::singleton()
            .language(lang)
            .is_some_and(|c| c.has_grammar())
    {
        let mut hl = SyntaxHighlighter::new(lang);
        hl.update(None, &Rope::from(text), Some(TS_PARSE_BUDGET));
        if let Some(tree) = hl.tree() {
            let src = text.as_bytes();
            let (mut out, mut ends, mut stack) = (Vec::new(), Vec::new(), vec![tree.root_node()]);
            while let Some(node) = stack.pop() {
                if out.len() >= MAX_SYMBOLS {
                    break;
                }
                while ends.last().is_some_and(|&end| node.start_byte() >= end) {
                    ends.pop();
                }
                let txt = |r: std::ops::Range<usize>| {
                    std::str::from_utf8(src.get(r)?).ok().map(str::trim)
                };
                let fld = |k: &str| {
                    node.child_by_field_name(k)
                        .and_then(|n| txt(n.byte_range()))
                };
                let sym = match (lang, node.kind()) {
                    ("rust", "impl_item") => fld("type").map(|ty| {
                        (
                            "impl",
                            fld("trait").map_or_else(|| ty.into(), |tr| format!("{tr} for {ty}")),
                        )
                    }),
                    ("typescript" | "tsx" | "javascript", "variable_declarator")
                        if ends.is_empty() =>
                    {
                        let f = node.child_by_field_name("value").is_some_and(|v| {
                            matches!(
                                v.kind(),
                                "arrow_function" | "function_expression" | "function"
                            )
                        });
                        fld("name").map(|n| (if f { "function" } else { "const" }, n.into()))
                    }
                    ("go", "type_spec") => fld("name").map(|n| {
                        (
                            match node.child_by_field_name("type").map(|t| t.kind()) {
                                Some("struct_type") => "struct",
                                Some("interface_type") => "interface",
                                _ => "type",
                            },
                            n.into(),
                        )
                    }),
                    ("css", "rule_set") => node
                        .named_child(0)
                        .and_then(|n| txt(n.byte_range()))
                        .map(|n| ("type", n.into())),
                    ("toml", "table" | "table_array_element") => node
                        .named_child(0)
                        .and_then(|n| txt(n.byte_range()))
                        .map(|n| ("module", n.into())),
                    ("yaml", "block_mapping_pair") if ends.is_empty() => {
                        fld("key").map(|n| ("module", n.into()))
                    }
                    _ => {
                        ts_kind(lang, node.kind()).and_then(|k| fld("name").map(|n| (k, n.into())))
                    }
                };
                let pushed = if let Some((kind, name)) = sym
                    && !name.is_empty()
                {
                    out.push(DocumentSymbol {
                        name: trunc(&name),
                        kind,
                        line: node.start_position().row + 1,
                        depth: ends.len(),
                    });
                    ends.push(node.end_byte());
                    true
                } else {
                    false
                };
                let mut cur = node.walk();
                if cur.goto_first_child() {
                    let s = stack.len();
                    loop {
                        stack.push(cur.node());
                        if !cur.goto_next_sibling() {
                            break;
                        }
                    }
                    stack[s..].reverse();
                } else if pushed {
                    ends.pop();
                }
            }
            return out;
        }
    }
    fallback_line_symbols(text, matches!(ext.as_str(), "md" | "mdx" | "markdown"))
}

fn ts_kind(lang: &str, kind: &str) -> Option<&'static str> {
    Some(match (lang, kind) {
        ("rust", "function_item")
        | ("python" | "bash", "function_definition")
        | ("go", "function_declaration" | "method_declaration") => "function",
        (
            "typescript" | "tsx" | "javascript",
            "function_declaration"
            | "generator_function_declaration"
            | "method_definition"
            | "method_signature"
            | "abstract_method_signature",
        ) => "function",
        ("rust", "struct_item") => "struct",
        ("rust", "enum_item") | ("typescript" | "tsx" | "javascript", "enum_declaration") => "enum",
        ("rust", "union_item") => "union",
        ("rust", "trait_item") => "trait",
        ("rust", "mod_item") => "module",
        ("rust", "type_item") | ("typescript" | "tsx" | "javascript", "type_alias_declaration") => {
            "type"
        }
        ("rust", "const_item") | ("go", "const_spec") => "const",
        ("rust", "static_item") => "static",
        ("rust", "macro_definition") => "macro",
        ("go", "var_spec") => "var",
        ("python", "class_definition")
        | (
            "typescript" | "tsx" | "javascript",
            "class_declaration" | "abstract_class_declaration",
        ) => "class",
        ("typescript" | "tsx" | "javascript", "interface_declaration") => "interface",
        ("typescript" | "tsx" | "javascript", "internal_module" | "module") => "namespace",
        _ => return None,
    })
}

fn ts_lang(ext: &str) -> Option<&'static str> {
    match ext {
        "rs" => Some("rust"),
        "ts" | "mts" | "cts" => Some("typescript"),
        "tsx" => Some("tsx"),
        "js" | "jsx" | "mjs" | "cjs" => Some("javascript"),
        "py" | "pyi" => Some("python"),
        "go" => Some("go"),
        "css" | "scss" => Some("css"),
        "toml" => Some("toml"),
        "yml" | "yaml" => Some("yaml"),
        "sh" | "bash" | "zsh" => Some("bash"),
        _ => None,
    }
}

fn trunc(name: &str) -> String {
    name.chars().take(MAX_NAME_CHARS).collect()
}

fn fallback_line_symbols(text: &str, is_md: bool) -> Vec<DocumentSymbol> {
    let (mut around, mut in_fence, mut out) = (Vec::new(), false, Vec::new());
    for (index, line) in text.lines().enumerate() {
        if out.len() == MAX_SYMBOLS {
            break;
        }
        let code = line.trim_start();
        let found = if is_md {
            if code.starts_with("```") || code.starts_with("~~~") {
                in_fence = !in_fence;
                None
            } else if !in_fence {
                let r = code.trim_start_matches('#');
                let lvl = code.len() - r.len();
                r.strip_prefix(' ')
                    .map(|s| s.trim().trim_end_matches('#').trim())
                    .filter(|n| (1..=6).contains(&lvl) && !n.is_empty())
                    .map(|n| (lvl, "heading", n))
            } else {
                None
            }
        } else {
            let mut toks = code.split_whitespace();
            let mut kw = toks.next();
            while let Some(w) = kw
                && matches!(
                    w,
                    "pub"
                        | "export"
                        | "default"
                        | "async"
                        | "unsafe"
                        | "static"
                        | "declare"
                        | "abstract"
                        | "final"
                )
            {
                kw = toks.next();
            }
            kw.zip(toks.next()).and_then(|(k, n)| {
                let kind = match k {
                    "fn" | "def" | "func" | "fun" | "function" => "function",
                    "class" => "class",
                    "struct" => "struct",
                    "enum" => "enum",
                    "interface" => "interface",
                    "trait" => "trait",
                    "impl" => "impl",
                    "module" | "mod" => "module",
                    _ => return None,
                };
                let clean = n
                    .trim_start_matches("mut ")
                    .split(['(', '<', '{', ':', ';', ' '])
                    .next()
                    .unwrap_or("");
                (!clean.is_empty()).then_some((line.len() - code.len(), kind, clean))
            })
        };
        let Some((indent, kind, name)) = found else {
            continue;
        };
        while around.last().is_some_and(|o| *o >= indent) {
            around.pop();
        }
        out.push(DocumentSymbol {
            name: trunc(name),
            kind,
            line: index + 1,
            depth: around.len(),
        });
        around.push(indent);
    }
    out
}
