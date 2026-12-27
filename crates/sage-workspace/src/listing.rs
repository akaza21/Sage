use std::{cmp::Ordering, collections::BinaryHeap, fs};

use sage_core::error::AppResult;
use sage_domain::{
    project::{DirectoryListing, WorkspaceEntry},
    resource::ResourceRef,
};

use crate::{
    Workspace, directory_skip, entry_kind, entry_rank, ignore_rules, join_contract_path,
    name_order, path_glob, skip_not_found, validate_relative_path,
};

/// Per-directory safety cap for Explorer listings (high enough for huge
/// real-world folders; `.git` is skipped and the frontend tree is virtualized).
pub const MAX_DIRECTORY_ENTRIES: usize = 50_000;

#[derive(Clone, Default)]
pub struct ListDirectoryOptions<'a> {
    pub max_entries: Option<usize>,
    pub include_byte_len: bool,
    pub hide_ignored: bool,
    pub excluded: Option<&'a path_glob::PathGlobs>,
    pub skip_root_target: bool,
    pub ignore_rules: Option<&'a ignore_rules::IgnoreRules>,
}

struct RankedEntry {
    rank: u8,
    entry: WorkspaceEntry,
}

impl RankedEntry {
    fn cmp_key(&self, other_rank: u8, other_name: &str) -> Ordering {
        self.rank
            .cmp(&other_rank)
            .then_with(|| name_order::explorer_name_cmp(&self.entry.name, other_name))
    }
}

impl Ord for RankedEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.cmp_key(other.rank, &other.entry.name)
    }
}

impl PartialOrd for RankedEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for RankedEntry {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for RankedEntry {}

impl Workspace {
    pub fn list_directory(&self, resource: &ResourceRef) -> AppResult<DirectoryListing> {
        self.list_directory_with_options(
            resource,
            ListDirectoryOptions {
                include_byte_len: true,
                ..ListDirectoryOptions::default()
            },
        )
    }

    pub fn list_directory_with_options(
        &self,
        resource: &ResourceRef,
        options: ListDirectoryOptions<'_>,
    ) -> AppResult<DirectoryListing> {
        let relative_path = self.validate_resource(resource, true)?;
        let directory = self.resolve_existing(&relative_path, true)?;
        let listing_dir = fs::read_dir(&directory)?;
        let loaded_rules = options.ignore_rules.is_none().then(|| {
            ignore_rules::IgnoreRules::load(
                &self.root,
                true,
                ignore_rules::global_excludes_path().as_deref(),
            )
        });
        let rules = options
            .ignore_rules
            .or(loaded_rules.as_ref())
            .expect("ignore rules");
        let (chain, folder_ignored) =
            rules.chain_for(&relative_path, ignore_rules::RuleFiles::probe(&directory));
        if options.hide_ignored && folder_ignored {
            return Ok(DirectoryListing {
                resource: self.resource_unchecked(&relative_path),
                entries: Vec::new(),
                truncated: false,
            });
        }
        let cap = options
            .max_entries
            .unwrap_or(MAX_DIRECTORY_ENTRIES)
            .min(MAX_DIRECTORY_ENTRIES);
        let mut heap: BinaryHeap<RankedEntry> = BinaryHeap::with_capacity(cap.min(256));
        let mut admitted = 0_usize;
        let mut truncated = false;

        for entry in listing_dir {
            let Some(entry) = skip_not_found(entry)? else {
                continue;
            };
            let entry_name = entry.file_name();
            if directory_skip::skip_workspace_directory_name(&entry_name) {
                continue;
            }
            let Some(name) = entry_name.to_str().filter(|name| !name.contains('\\')) else {
                continue;
            };
            if options.skip_root_target
                && relative_path.is_empty()
                && ((cfg!(windows) && name.eq_ignore_ascii_case("target")) || name == "target")
            {
                continue;
            }
            let Some(file_type) = skip_not_found(entry.file_type())? else {
                continue;
            };
            let path = join_contract_path(&relative_path, name);
            validate_relative_path(&path, false)?;
            if options.excluded.is_some_and(|ex| ex.matches(&path)) {
                continue;
            }
            let ignored = folder_ignored || rules.is_ignored(&chain, &path, file_type.is_dir());
            if options.hide_ignored && ignored {
                continue;
            }
            if cap == 0 {
                truncated = true;
                break;
            }
            if admitted >= MAX_DIRECTORY_ENTRIES {
                truncated = true;
                break;
            }
            let kind = entry_kind(file_type);
            let rank = entry_rank(kind);
            if heap.len() < cap {
                let Some(byte_len) = entry_byte_len(&entry, &options, file_type)? else {
                    continue;
                };
                admitted += 1;
                heap.push(RankedEntry {
                    rank,
                    entry: WorkspaceEntry {
                        name: name.into(),
                        resource: self.resource_unchecked(&path),
                        kind: kind.into(),
                        byte_len,
                        ignored,
                    },
                });
            } else {
                truncated = true;
                let keep = heap
                    .peek()
                    .is_some_and(|worst| worst.cmp_key(rank, name) == Ordering::Greater);
                if keep {
                    let Some(byte_len) = entry_byte_len(&entry, &options, file_type)? else {
                        continue;
                    };
                    admitted += 1;
                    heap.pop();
                    heap.push(RankedEntry {
                        rank,
                        entry: WorkspaceEntry {
                            name: name.into(),
                            resource: self.resource_unchecked(&path),
                            kind: kind.into(),
                            byte_len,
                            ignored,
                        },
                    });
                } else {
                    admitted += 1;
                }
            }
        }

        let entries = heap
            .into_sorted_vec()
            .into_iter()
            .map(|item| item.entry)
            .collect();

        Ok(DirectoryListing {
            resource: self.resource_unchecked(&relative_path),
            entries,
            truncated,
        })
    }
}

fn entry_byte_len(
    entry: &fs::DirEntry,
    options: &ListDirectoryOptions<'_>,
    file_type: fs::FileType,
) -> AppResult<Option<Option<u64>>> {
    if options.include_byte_len && file_type.is_file() {
        let Some(meta) = skip_not_found(entry.metadata())? else {
            return Ok(None);
        };
        Ok(Some(Some(meta.len())))
    } else {
        Ok(Some(None))
    }
}
