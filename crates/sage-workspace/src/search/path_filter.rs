use sage_core::error::{AppError, AppResult};

use crate::path_glob::{
    Segments, compile_segments, segments_match, segments_match_any_prefix, valid_path_glob,
};

use super::types::{MAX_SEARCH_FILTER_BYTES, MAX_SEARCH_FILTER_PATTERNS};

pub(super) struct CompiledFilter {
    includes: CompiledGlobs,
    excludes: CompiledGlobs,
    any_unanchored_include: bool,
    include_prefixes: Vec<Segments>,
}

#[derive(Default)]
struct CompiledGlobs {
    names: Vec<String>,
    suffixes: Vec<String>,
    others: Vec<Segments>,
}

impl CompiledGlobs {
    fn new(patterns: &[String]) -> Self {
        let mut globs = Self::default();
        for pattern in patterns {
            let last = pattern
                .strip_prefix("**/")
                .filter(|rest| !rest.contains('/'));
            let wild = |text: &str| text.contains(['*', '?']);
            match last {
                Some(name) if !wild(name) => globs.names.push(name.into()),
                Some(name) if name.starts_with('*') && !wild(&name[1..]) => {
                    globs.suffixes.push(name[1..].into())
                }
                _ => globs.others.push(compile_segments(pattern)),
            }
        }
        globs
    }

    fn is_empty(&self) -> bool {
        self.names.is_empty() && self.suffixes.is_empty() && self.others.is_empty()
    }

    fn matches_parts(&self, parts: &[&str]) -> bool {
        if !self.names.is_empty()
            && parts
                .iter()
                .any(|part| self.names.iter().any(|name| name == part))
        {
            return true;
        }
        if !self.suffixes.is_empty()
            && parts
                .iter()
                .any(|part| self.suffixes.iter().any(|suffix| part.ends_with(suffix)))
        {
            return true;
        }
        self.others
            .iter()
            .any(|pattern| segments_match_any_prefix(pattern, parts, true))
    }
}

impl CompiledFilter {
    pub(super) fn new(includes: &[String], excludes: &[String]) -> Self {
        let any_unanchored_include = includes
            .iter()
            .any(|pattern| pattern == "**" || pattern.starts_with("**/"));
        let mut include_prefixes = Vec::new();
        if !any_unanchored_include {
            for pattern in includes {
                for (end, _) in pattern.match_indices('/') {
                    include_prefixes.push(compile_segments(&pattern[..end]));
                }
            }
        }
        Self {
            includes: CompiledGlobs::new(includes),
            excludes: CompiledGlobs::new(excludes),
            any_unanchored_include,
            include_prefixes,
        }
    }

    pub(super) fn path_is_admitted(&self, path: &str) -> bool {
        if self.includes.is_empty() && self.excludes.is_empty() {
            return true;
        }
        with_split_parts(path, |parts| {
            (self.includes.is_empty() || self.includes.matches_parts(parts))
                && !self.excludes.matches_parts(parts)
        })
    }

    pub(super) fn directory_is_admitted(&self, path: &str) -> bool {
        if self.includes.is_empty() && self.excludes.is_empty() {
            return true;
        }
        with_split_parts(path, |parts| {
            if self.excludes.matches_parts(parts) {
                return false;
            }
            self.includes.is_empty()
                || self.any_unanchored_include
                || self.includes.matches_parts(parts)
                || self
                    .include_prefixes
                    .iter()
                    .any(|prefix| segments_match(prefix, parts))
        })
    }
}

fn with_split_parts<R>(path: &str, f: impl FnOnce(&[&str]) -> R) -> R {
    let mut stack = [""; 64];
    let mut count = 0;
    for part in path.split('/') {
        if count == stack.len() {
            let parts: Vec<&str> = path.split('/').collect();
            return f(&parts);
        }
        stack[count] = part;
        count += 1;
    }
    f(&stack[..count])
}

pub(super) fn validate_patterns(includes: &[String], excludes: &[String]) -> AppResult<()> {
    if includes.len() > MAX_SEARCH_FILTER_PATTERNS || excludes.len() > MAX_SEARCH_FILTER_PATTERNS {
        return Err(invalid_filter("has too many patterns"));
    }
    let total_bytes = includes
        .iter()
        .chain(excludes)
        .map(String::len)
        .sum::<usize>();
    if total_bytes > MAX_SEARCH_FILTER_BYTES {
        return Err(invalid_filter("exceeds the total byte limit"));
    }
    for pattern in includes.iter().chain(excludes) {
        if !valid_path_glob(pattern) {
            return Err(invalid_filter("contains an invalid pattern"));
        }
    }
    Ok(())
}

/// Splits the Search panel's comma-separated `files to include` and `files to
/// exclude` fields into `(includes, excludes)` globs. `!pattern` moves a
/// pattern to the other list. As in VS Code, a pattern matches at any depth
/// (`tests/**` becomes `**/tests/**`) unless `./` or `/` anchors it to the root.
pub fn search_globs(include_field: &str, exclude_field: &str) -> (Vec<String>, Vec<String>) {
    let (mut includes, mut excludes) = (Vec::new(), Vec::new());
    for (field, is_exclude_field) in [(include_field, false), (exclude_field, true)] {
        for raw in field.split(',').map(str::trim) {
            let (negated, raw) = raw
                .strip_prefix('!')
                .map_or((false, raw), |rest| (true, rest.trim()));
            let raw = raw.replace('\\', "/");
            let anchored = raw.starts_with("./") || raw.starts_with('/');
            let pattern = raw.trim_start_matches("./").trim_matches('/');
            if pattern.is_empty() {
                continue;
            }
            let pattern = if anchored || pattern.starts_with("**") {
                pattern.to_owned()
            } else {
                format!("**/{pattern}")
            };
            if negated != is_exclude_field {
                &mut excludes
            } else {
                &mut includes
            }
            .push(pattern);
        }
    }
    (includes, excludes)
}

fn invalid_filter(reason: &str) -> AppError {
    AppError::InvalidRequest(format!("workspace search path filter {reason}"))
}
