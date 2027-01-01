use std::collections::{HashMap, HashSet};

use sage_domain::resource::ResourceRef;
use sage_workspace::search::replace::{Replacer, ShownMatches};

use sage_gpui_core::runtime::{ReplacedFile, SearchHit};

use super::rail_search_model::split_file_name_and_dir;

pub struct FoundMatch {
    pub hit: SearchHit,
    pub new_text: Option<String>,
}

pub struct SearchFileGroup {
    pub key: String,
    pub resource: ResourceRef,
    pub fingerprint: String,
    pub file_name: String,
    pub dir_path: String,
    pub matches: Vec<FoundMatch>,
}

pub(super) struct SearchFolder {
    pub(super) key: String,
    pub(super) path: String,
    pub(super) name: String,
    pub(super) match_count: usize,
}

#[derive(Clone, Copy)]
pub(super) enum SearchRow {
    Folder(usize),
    File(usize),
    Match(usize, usize),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum ResultScope {
    All,
    Folder(String),
    File(String),
    Match(String, (u32, u32)),
}

impl ResultScope {
    pub(super) fn name(&self) -> String {
        match self {
            Self::All => "search-all".to_owned(),
            Self::Folder(folder) => format!("search-folder-{folder}"),
            Self::File(file) => format!("search-file-{file}"),
            Self::Match(file, (line, column)) => format!("search-match-{file}:{line}:{column}"),
        }
    }

    fn includes(&self, key: &str, position: (u32, u32)) -> bool {
        match self {
            Self::All => true,
            Self::Folder(folder) => key.starts_with(folder),
            Self::File(file) => file == key,
            Self::Match(file, at) => file == key && *at == position,
        }
    }
}

pub(super) fn position(hit: &SearchHit) -> (u32, u32) {
    (hit.line_number, hit.column_number)
}

fn resource_key(resource: &ResourceRef) -> String {
    format!("{}:{}", resource.root_id, resource.relative_path)
}

pub fn group_search_hits(hits: Vec<SearchHit>) -> Vec<SearchFileGroup> {
    let mut index_by_key: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<SearchFileGroup> = Vec::new();
    for hit in hits {
        let key = resource_key(&hit.resource);
        let index = *index_by_key.entry(key).or_insert_with_key(|key| {
            let (file_name, dir_path) = split_file_name_and_dir(&hit.resource.relative_path);
            groups.push(SearchFileGroup {
                key: key.clone(),
                resource: hit.resource.clone(),
                fingerprint: hit.fingerprint.clone(),
                file_name: file_name.to_owned(),
                dir_path: dir_path.to_owned(),
                matches: Vec::new(),
            });
            groups.len() - 1
        });
        groups[index].matches.push(FoundMatch {
            hit,
            new_text: None,
        });
    }
    groups
}

#[derive(Default)]
pub(super) struct SearchResults {
    pub(super) groups: Vec<SearchFileGroup>,
    pub(super) folders: Vec<SearchFolder>,
    pub(super) rows: Vec<(usize, SearchRow)>,
    pub(super) as_tree: bool,
    collapsed: HashSet<String>,
}

impl SearchResults {
    pub(super) fn new(hits: Vec<SearchHit>, as_tree: bool) -> Self {
        let mut results = Self {
            groups: group_search_hits(hits),
            as_tree,
            ..Self::default()
        };
        results.rebuild_rows();
        results
    }

    fn rebuild_rows(&mut self) {
        self.groups.retain(|group| !group.matches.is_empty());
        self.rows.clear();
        self.folders.clear();
        let groups = std::mem::take(&mut self.groups);
        let mut files: Vec<usize> = (0..groups.len()).collect();
        if self.as_tree {
            files.sort_by(|a, b| groups[*a].key.split('/').cmp(groups[*b].key.split('/')));
            let root_id = |file: usize| &groups[file].resource.root_id;
            for root in files.chunk_by(|a, b| root_id(*a) == root_id(*b)) {
                self.push_folder_contents(&groups, root, root_id(root[0]).len() + 1, 0);
            }
        } else {
            self.push_files(&groups, &files, 0);
        }
        self.groups = groups;
    }

    fn push_files(&mut self, groups: &[SearchFileGroup], files: &[usize], depth: usize) {
        for &file in files {
            self.rows.push((depth, SearchRow::File(file)));
            if !self.collapsed.contains(&groups[file].key) {
                let matches = 0..groups[file].matches.len();
                self.rows
                    .extend(matches.map(|found| (depth, SearchRow::Match(file, found))));
            }
        }
    }

    fn push_folder_contents(
        &mut self,
        groups: &[SearchFileGroup],
        files: &[usize],
        start: usize,
        depth: usize,
    ) {
        let folder_through = |file: usize, from: usize| {
            let key = &groups[file].key;
            let slash = key[from..].find('/')?;
            Some(&key[..=from + slash])
        };
        let (nested, direct): (Vec<usize>, Vec<usize>) = files
            .iter()
            .partition(|file| folder_through(**file, start).is_some());
        for inside in nested.chunk_by(|a, b| folder_through(*a, start) == folder_through(*b, start))
        {
            let last = &groups[inside[inside.len() - 1]];
            let mut key = "";
            while let Some(deeper) = folder_through(inside[0], start.max(key.len()))
                && last.key.starts_with(deeper)
            {
                key = deeper;
            }
            let root_end = last.resource.root_id.len() + 1;
            self.rows
                .push((depth, SearchRow::Folder(self.folders.len())));
            self.folders.push(SearchFolder {
                key: key.to_owned(),
                path: key[root_end..key.len() - 1].to_owned(),
                name: key[start..key.len() - 1].to_owned(),
                match_count: inside.iter().map(|file| groups[*file].matches.len()).sum(),
            });
            if !self.collapsed.contains(key) {
                self.push_folder_contents(groups, inside, key.len(), depth + 1);
            }
        }
        self.push_files(groups, &direct, depth);
    }

    pub(super) fn toggle_tree(&mut self) {
        self.as_tree = !self.as_tree;
        self.rebuild_rows();
    }

    pub(super) fn count(&self, scope: &ResultScope) -> [usize; 2] {
        let mut counts = [0; 2];
        for group in &self.groups {
            let found = group
                .matches
                .iter()
                .filter(|found| scope.includes(&group.key, position(&found.hit)))
                .count();
            counts[0] += found;
            counts[1] += usize::from(found > 0);
        }
        counts
    }

    pub(super) fn is_collapsed(&self, key: &str) -> bool {
        self.collapsed.contains(key)
    }

    pub(super) fn toggle_collapsed(&mut self, key: String) {
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        self.rebuild_rows();
    }

    pub(super) fn collapse_all(&mut self) {
        self.collapsed = self
            .groups
            .iter()
            .flat_map(|group| {
                let folders = group.key.match_indices('/');
                folders
                    .map(|(at, _)| group.key[..=at].to_owned())
                    .chain([group.key.clone()])
            })
            .collect();
        self.rebuild_rows();
    }

    fn scope_of(&self, row: SearchRow) -> ResultScope {
        match row {
            SearchRow::Folder(folder) => ResultScope::Folder(self.folders[folder].key.clone()),
            SearchRow::File(file) => ResultScope::File(self.groups[file].key.clone()),
            SearchRow::Match(file, found) => {
                let group = &self.groups[file];
                ResultScope::Match(group.key.clone(), position(&group.matches[found].hit))
            }
        }
    }

    fn scopes(&self) -> Vec<ResultScope> {
        self.rows
            .iter()
            .map(|(_, row)| self.scope_of(*row))
            .collect()
    }

    /// Takes `scope` out and returns the row that takes its place.
    pub(super) fn dismiss(&mut self, scope: &ResultScope) -> Option<ResultScope> {
        let before = self.scopes();
        let at = before.iter().position(|row| row == scope).unwrap_or(0);
        for group in &mut self.groups {
            let key = &group.key;
            group
                .matches
                .retain(|found| !scope.includes(key, position(&found.hit)));
        }
        self.rebuild_rows();
        let left = self.scopes();
        let (above, below) = before.split_at(at);
        let mut nearest = below.iter().chain(above.iter().rev());
        nearest.find(|row| left.contains(row)).cloned()
    }

    pub(super) fn preview(&mut self, replacer: Option<&Replacer>) {
        let found = self.groups.iter_mut().flat_map(|group| &mut group.matches);
        for FoundMatch { hit, new_text } in found {
            *new_text = replacer.map(|replacer| {
                replacer
                    .replacement_at(&hit.preview, &hit.preview_match)
                    .unwrap_or_else(|_| "…".to_owned())
            });
        }
    }

    pub(super) fn to_replace(&self, scope: &ResultScope) -> Vec<(ShownMatches, String)> {
        self.groups
            .iter()
            .filter_map(|group| {
                let replaced: HashMap<_, _> = group
                    .matches
                    .iter()
                    .map(|found| position(&found.hit))
                    .map(|at| (at, scope.includes(&group.key, at)))
                    .collect();
                replaced.values().any(|replace| *replace).then(|| {
                    let resource = group.resource.clone();
                    let shown = ShownMatches { resource, replaced };
                    (shown, group.fingerprint.clone())
                })
            })
            .collect()
    }

    pub(super) fn apply_replaced(&mut self, files: &mut [ReplacedFile]) {
        for file in files {
            let key = resource_key(&file.resource);
            if let Some(group) = self.groups.iter_mut().find(|group| group.key == key) {
                group.fingerprint.clone_from(&file.fingerprint);
                group.matches = std::mem::take(&mut file.kept)
                    .into_iter()
                    .map(|hit| FoundMatch {
                        hit,
                        new_text: None,
                    })
                    .collect();
            }
        }
        self.rebuild_rows();
    }
}
