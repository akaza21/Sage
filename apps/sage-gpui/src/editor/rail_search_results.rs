use std::collections::{HashMap, HashSet};

use sage_domain::resource::ResourceRef;

use crate::runtime::SearchHit;

use super::rail_search_model::split_file_name_and_dir;

pub struct SearchFileGroup {
    pub key: String,
    pub resource: ResourceRef,
    pub file_name: String,
    pub dir_path: String,
    pub matches: Vec<SearchHit>,
}

#[derive(Clone, Copy)]
pub(super) enum SearchRow {
    File(usize),
    Match(usize, usize),
}

/// The part of the results that Dismiss acts on.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum ResultScope {
    All,
    File(String),
    Match(String, (u32, u32)),
}

impl ResultScope {
    pub(super) fn name(&self) -> String {
        match self {
            Self::All => "search-all".to_owned(),
            Self::File(file) => format!("search-file-{file}"),
            Self::Match(file, (line, column)) => format!("search-match-{file}:{line}:{column}"),
        }
    }

    fn includes(&self, key: &str, position: (u32, u32)) -> bool {
        match self {
            Self::All => true,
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

/// Groups workspace search hits by file in the order they were found.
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
                file_name: file_name.to_owned(),
                dir_path: dir_path.to_owned(),
                matches: Vec::new(),
            });
            groups.len() - 1
        });
        groups[index].matches.push(hit);
    }
    groups
}

#[derive(Default)]
pub(super) struct SearchResults {
    pub(super) groups: Vec<SearchFileGroup>,
    pub(super) rows: Vec<SearchRow>,
    collapsed: HashSet<String>,
}

impl SearchResults {
    pub(super) fn new(hits: Vec<SearchHit>) -> Self {
        let mut results = Self {
            groups: group_search_hits(hits),
            ..Self::default()
        };
        results.rebuild_rows();
        results
    }

    fn rebuild_rows(&mut self) {
        self.groups.retain(|group| !group.matches.is_empty());
        self.rows.clear();
        for (file, group) in self.groups.iter().enumerate() {
            self.rows.push(SearchRow::File(file));
            if !self.collapsed.contains(&group.key) {
                let matches = 0..group.matches.len();
                self.rows
                    .extend(matches.map(|found| SearchRow::Match(file, found)));
            }
        }
    }

    pub(super) fn count(&self, scope: &ResultScope) -> [usize; 2] {
        let mut counts = [0; 2];
        for group in &self.groups {
            let found = group
                .matches
                .iter()
                .filter(|found| scope.includes(&group.key, position(found)))
                .count();
            counts[0] += found;
            counts[1] += usize::from(found > 0);
        }
        counts
    }

    pub(super) fn is_collapsed(&self, key: &str) -> bool {
        self.collapsed.contains(key)
    }

    pub(super) fn toggle_file(&mut self, key: String) {
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        self.rebuild_rows();
    }

    pub(super) fn collapse_all(&mut self) {
        self.collapsed = self.groups.iter().map(|group| group.key.clone()).collect();
        self.rebuild_rows();
    }

    pub(super) fn dismiss(&mut self, scope: &ResultScope) {
        for group in &mut self.groups {
            let key = &group.key;
            group
                .matches
                .retain(|found| !scope.includes(key, position(found)));
        }
        self.rebuild_rows();
    }
}
