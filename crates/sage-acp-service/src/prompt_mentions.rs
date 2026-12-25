use sage_acp_core::path_is_secret;
use sage_core::limits::prompt_files::FILE_BYTES;
use sage_workspace::{
    RootIdentity, Workspace, decode_text_bytes,
    ignore_rules::{FolderChain, IgnoreRules, RuleFiles, global_excludes_path},
    leaf_identity, open_workspace_text_file,
    search::handle_contract_relative,
    validate_contract_path,
};
use std::{fs::File, path::Path};

pub(crate) const MENTION_COUNT: usize = 16;
const PROBE_COUNT: usize = 4 * MENTION_COUNT;
const TOKEN_BYTES: usize = 4096;
const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"'];

pub(crate) use sage_acp_core::{Mention, Mentions};

pub fn mention_tokens(text: &str) -> Vec<&str> {
    let mut tokens: Vec<&str> = Vec::new();
    let (mut previous, mut before) = (None, None);
    for (index, character) in text.char_indices() {
        let opens = |c: Option<char>| c.is_none_or(char::is_whitespace);
        let starts =
            character == '@' && (opens(previous) || previous == Some('(') && opens(before));
        (before, previous) = (previous, Some(character));
        if !starts {
            continue;
        }
        let rest = &text[index + 1..];
        let token = match rest.strip_prefix('"') {
            Some(quoted) => match quoted.find(['"', '\n']) {
                Some(end) if quoted[end..].starts_with('"') => &quoted[..end],
                _ => continue,
            },
            None => rest.split(char::is_whitespace).next().unwrap_or_default(),
        };
        if token.is_empty() || token.len() > TOKEN_BYTES || tokens.contains(&token) {
            continue;
        }
        tokens.push(token);
        if tokens.len() == PROBE_COUNT {
            break;
        }
    }
    tokens
}

pub struct MentionRoot {
    pub workspace: Workspace,
    pub name: String,
}

pub fn resolve(tokens: &[String], roots: &[MentionRoot], embed: bool, budget: usize) -> Mentions {
    let mut budget = budget;
    let mut probes = 0;
    let mut seen: Vec<RootIdentity> = Vec::new();
    let mut found: Vec<Mention> = Vec::new();
    for token in tokens {
        if found.len() == MENTION_COUNT || probes == PROBE_COUNT {
            break;
        }
        let trimmed = token.trim_end_matches(TRAILING);
        let spellings = std::iter::once(token.as_str())
            .chain((trimmed != token && !trimmed.is_empty()).then_some(trimmed));
        let opened = spellings.take(PROBE_COUNT - probes).find_map(|spelling| {
            probes += 1;
            let (roots, relative) = target(spelling, roots)?;
            roots
                .iter()
                .find_map(|root| open(&root.workspace, relative))
        });
        let Some((root, file, size, identity, relative)) = opened else {
            continue;
        };
        if seen.contains(&identity) {
            continue;
        }
        seen.push(identity);
        if let Some(mention) = mention(root, file, size, &relative, embed, &mut budget) {
            found.push(mention);
        }
    }
    Mentions((!found.is_empty()).then(|| found.into()))
}

fn target<'a>(spelling: &'a str, roots: &'a [MentionRoot]) -> Option<(&'a [MentionRoot], &'a str)> {
    let Some((qualifier, relative)) = spelling.split_once(':') else {
        return Some((roots, spelling));
    };
    let by_id = roots
        .iter()
        .position(|r| r.workspace.root_id() == qualifier);
    let mut named = roots
        .iter()
        .enumerate()
        .filter(|(_, r)| r.name == qualifier);
    let index = by_id.or_else(|| match (named.next(), named.next()) {
        (Some((index, _)), None) => Some(index),
        _ => None,
    })?;
    Some((std::slice::from_ref(&roots[index]), relative))
}

type Opened<'a> = (&'a Workspace, File, u64, RootIdentity, String);

fn open<'a>(root: &'a Workspace, relative: &str) -> Option<Opened<'a>> {
    if relative.contains([':', '\0']) {
        return None;
    }
    validate_contract_path(relative, false).ok()?;
    let file = open_workspace_text_file(root.root(), root.root_identity(), relative, None).ok()?;
    let metadata = file.metadata().ok()?;
    let identity = leaf_identity(&file, &metadata).ok()?;
    let canonical = handle_contract_relative(root, &file).ok()?;
    Some((root, file, metadata.len(), identity, canonical))
}

fn mention(
    root: &Workspace,
    file: File,
    size: u64,
    relative: &str,
    embed: bool,
    budget: &mut usize,
) -> Option<Mention> {
    let path = root.root().join(relative);
    if file_is_excluded(&path).unwrap_or(true) {
        return None;
    }
    let mut mention = Mention {
        uri: url::Url::from_file_path(&path).ok()?.to_string(),
        name: relative.rsplit('/').next().unwrap_or(relative).to_owned(),
        size,
        text: None,
    };
    *budget = budget.checked_sub(mention.link_bytes())?;
    let cap = FILE_BYTES.min(*budget);
    if embed && size <= cap as u64 && !path_is_secret(Path::new(relative), false) {
        mention.text = read_text(file, cap);
    }
    *budget -= mention.text.as_ref().map_or(0, String::len);
    Some(mention)
}

fn read_text(file: File, cap: usize) -> Option<String> {
    let bytes = sage_core::bounded_read::read_capped(file, cap as u64).ok()??;
    decode_text_bytes(bytes).ok()
}

fn honoured(rules: &IgnoreRules) -> Result<(), &'static str> {
    if rules.every_source_honoured() {
        Ok(())
    } else {
        Err("Attachment ignore rules could not be applied in full.")
    }
}

fn scope(parent: &Path) -> Result<(&Path, IgnoreRules, FolderChain, bool), &'static str> {
    let root = parent
        .ancestors()
        .find(|p| p.join(".git").exists())
        .unwrap_or(parent);
    let rules = IgnoreRules::load(root, true, global_excludes_path().as_deref());
    let relative_parent = relative(root, parent)?;
    let (chain, ignored) = rules.chain_for(&relative_parent, RuleFiles::probe(parent));
    honoured(&rules)?;
    Ok((root, rules, chain, ignored))
}

fn file_is_excluded(path: &Path) -> Result<bool, &'static str> {
    let parent = path.parent().ok_or("Cannot attach a filesystem root.")?;
    let (root, rules, chain, ignored) = scope(parent)?;
    Ok(ignored || always_skipped(path) || rules.is_ignored(&chain, &relative(root, path)?, false))
}

fn always_skipped(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c.as_os_str().to_str(), Some(".git" | "node_modules")))
}

fn relative(root: &Path, path: &Path) -> Result<String, &'static str> {
    let value = path
        .strip_prefix(root)
        .map_err(|_| "Attachment left its selected root.")?
        .to_str()
        .ok_or("Attachment path is not UTF-8.")?;
    #[cfg(windows)]
    let value = value.replace('\\', "/");
    #[cfg(not(windows))]
    let value = value.to_owned();
    if value.len() > 4096 {
        return Err("Attachment path exceeds 4096 bytes.");
    }
    Ok(value)
}
