//! Whole project-relative `/` paths; a standalone `**` segment matches zero or
//! more segments; case-sensitive.
//! Mirrored in src/domain/pathGlob.ts.

pub const MAX_PATH_GLOB_BYTES: usize = 256;
pub const MAX_GLOBS: usize = 50;

pub const DEFAULT_FILES_EXCLUDE: &[&str] = &[
    "**/.git",
    "**/.svn",
    "**/.hg",
    "**/CVS",
    "**/.DS_Store",
    "**/Thumbs.db",
];

pub fn default_files_exclude() -> Vec<String> {
    DEFAULT_FILES_EXCLUDE
        .iter()
        .map(|pattern| (*pattern).into())
        .collect()
}

pub fn valid_path_glob(pattern: &str) -> bool {
    !pattern.is_empty()
        && pattern.len() <= MAX_PATH_GLOB_BYTES
        && !pattern.starts_with(['/', '~'])
        && !pattern.contains(['\\', ':', '\0'])
        && !pattern.chars().any(char::is_control)
        && pattern
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

pub(crate) type Segments = Vec<Option<Vec<char>>>;

pub(crate) fn compile_segments(text: &str) -> Segments {
    text.split('/')
        .map(|segment| (segment != "**").then(|| segment.chars().collect()))
        .collect()
}

pub(crate) fn segments_match(pattern: &Segments, path: &[&str]) -> bool {
    segments_match_any_prefix(pattern, path, false)
}

/// When `any_prefix` is true, returns whether `pattern` matches `path` or any
/// non-empty folder prefix `&path[..k]` in a single pass.
pub(crate) fn segments_match_any_prefix(
    pattern: &Segments,
    path: &[&str],
    any_prefix: bool,
) -> bool {
    let width = path.len() + 1;
    if width <= 64 {
        let mut previous = [false; 64];
        let mut current = [false; 64];
        return run_segments_dp(
            pattern,
            path,
            &mut previous[..width],
            &mut current[..width],
            any_prefix,
        );
    }
    let mut previous = vec![false; width];
    let mut current = vec![false; width];
    run_segments_dp(pattern, path, &mut previous, &mut current, any_prefix)
}

fn run_segments_dp<'a>(
    pattern: &Segments,
    path: &[&str],
    mut previous: &'a mut [bool],
    mut current: &'a mut [bool],
    any_prefix: bool,
) -> bool {
    previous[0] = true;
    for segment in pattern {
        current[0] = segment.is_none() && previous[0];
        for index in 1..current.len() {
            current[index] = match segment {
                None => previous[index] || current[index - 1],
                Some(characters) => {
                    previous[index - 1] && segment_matches(characters, path[index - 1])
                }
            };
        }
        std::mem::swap(&mut previous, &mut current);
    }
    if any_prefix {
        previous[1..].iter().any(|&matched| matched)
    } else {
        previous[path.len()]
    }
}

fn segment_matches(pattern: &[char], value: &str) -> bool {
    if value.is_ascii() {
        wildcard_matches(pattern, value.as_bytes())
    } else {
        wildcard_matches(pattern, &value.chars().collect::<Vec<_>>())
    }
}

fn wildcard_matches<T: Copy>(pattern: &[char], value: &[T]) -> bool
where
    char: From<T>,
{
    let (mut pattern_index, mut value_index, mut star_index, mut retry_index) = (0, 0, None, 0);
    // `*` is tried before a literal match, so a name containing `*` still
    // records the backtrack point.
    while value_index < value.len() {
        let next = pattern.get(pattern_index).copied();
        if next == Some('*') {
            star_index = Some(pattern_index);
            pattern_index += 1;
            retry_index = value_index;
        } else if next == Some('?') || next == value.get(value_index).map(|&c| char::from(c)) {
            pattern_index += 1;
            value_index += 1;
        } else if let Some(star) = star_index {
            pattern_index = star + 1;
            retry_index += 1;
            value_index = retry_index;
        } else {
            return false;
        }
    }
    pattern[pattern_index..]
        .iter()
        .all(|character| *character == '*')
}

#[derive(Debug, Default)]
pub struct PathGlobs {
    names: Vec<String>,
    suffixes: Vec<String>,
    others: Vec<Segments>,
}

impl PathGlobs {
    pub fn new(patterns: &[String]) -> Self {
        let mut globs = Self::default();
        for pattern in patterns {
            if !valid_path_glob(pattern) {
                tracing::warn!(bytes = pattern.len(), "invalid path glob skipped");
                continue;
            }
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

    /// Deterministic 64-bit signature of the compiled exclude rules for cache keying.
    pub(crate) fn signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.names.hash(&mut hasher);
        self.suffixes.hash(&mut hasher);
        self.others.hash(&mut hasher);
        hasher.finish()
    }

    pub fn matches(&self, path: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        if self.names.iter().any(|candidate| candidate == name)
            || self
                .suffixes
                .iter()
                .any(|suffix| name.ends_with(suffix.as_str()))
        {
            return true;
        }
        if self.others.is_empty() {
            return false;
        }
        let first = path.split('/').next().unwrap_or(path);
        let mut stack = [""; 64];
        let mut heap: Option<Vec<&str>> = None;
        let mut count = 0;
        let mut split_ready = false;
        self.others.iter().any(|pattern| {
            let ends_fit = |end: Option<&Option<Vec<char>>>, part: &str| match end {
                Some(Some(characters)) => segment_matches(characters, part),
                _ => true,
            };
            if !ends_fit(pattern.first(), first) || !ends_fit(pattern.last(), name) {
                return false;
            }
            if !split_ready {
                split_ready = true;
                for part in path.split('/') {
                    if count == stack.len() {
                        heap = Some(path.split('/').collect());
                        break;
                    }
                    stack[count] = part;
                    count += 1;
                }
            }
            let parts = heap.as_deref().unwrap_or(&stack[..count]);
            segments_match(pattern, parts)
        })
    }
}
