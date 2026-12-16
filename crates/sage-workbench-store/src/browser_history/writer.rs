use std::collections::VecDeque;

use rusqlite::Connection;

use super::store;

const MAX_TABS_TRACKED: usize = 32;
pub(crate) const SAME_DOCUMENT_FOLD_MS: i64 = 5_000;
const SAME_URL_DEDUPE_MS: i64 = 60_000;
pub(crate) const PRUNE_EVERY: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    Visit {
        tab: String,
        url: String,
        title: Option<String>,
        visited_at: i64,
        same_document: bool,
    },
    Title {
        tab: String,
        title: String,
    },
    Favicon {
        origin: String,
        png: Vec<u8>,
        updated_at: i64,
    },
}

#[derive(Clone)]
struct LastVisit {
    tab: String,
    url: String,
    id: i64,
    visited_at: i64,
}

#[derive(Clone, Default)]
pub struct Writer {
    last: VecDeque<LastVisit>,
    since_prune: Option<usize>,
}

impl Writer {
    pub fn invalidate_visits(&mut self, batch: &[Write]) {
        for write in batch {
            if let Write::Visit { tab, .. } = write {
                self.last.retain(|last| last.tab != tab.as_str());
            }
        }
    }

    pub fn apply(
        &mut self,
        connection: &mut Connection,
        batch: &[Write],
        now: i64,
    ) -> rusqlite::Result<()> {
        let transaction = connection.transaction()?;
        let mut pending = self.clone();
        let mut inserted = 0;
        for write in batch {
            match write {
                Write::Visit {
                    tab,
                    url,
                    title,
                    visited_at,
                    same_document,
                } => {
                    if !store::admissible(url, *visited_at) {
                        continue;
                    }
                    // P3-5: dedupe repeat same-URL visits within 60 s per tab (not globally).
                    let same_url = pending
                        .latest(tab)
                        .filter(|last| {
                            last.url == *url
                                && (*visited_at - last.visited_at).abs() <= SAME_URL_DEDUPE_MS
                        })
                        .map(|last| last.id);
                    if let Some(id) = same_url
                        && store::touch_visit(&transaction, id, title.as_deref(), *visited_at)?
                    {
                        pending.remember(tab, url, id, *visited_at);
                        continue;
                    }
                    let fold = pending
                        .latest(tab)
                        .filter(|last| {
                            *same_document && visited_at - last.visited_at < SAME_DOCUMENT_FOLD_MS
                        })
                        .map(|last| last.id);
                    if let Some(id) = fold
                        && store::replace_url(&transaction, id, url, title.as_deref())?
                    {
                        pending.remember(tab, url, id, *visited_at);
                        continue;
                    }
                    let id = store::insert(&transaction, url, title.as_deref(), *visited_at)?;
                    inserted += 1;
                    pending.remember(tab, url, id, *visited_at);
                }
                Write::Title { tab, title } => {
                    if let Some(last) = pending.latest(tab) {
                        store::set_title(&transaction, last.id, title)?;
                    }
                }
                Write::Favicon {
                    origin,
                    png,
                    updated_at,
                } => {
                    super::favicons::upsert_favicon(&transaction, origin, png, *updated_at)?;
                }
            }
        }
        let since = pending
            .since_prune
            .map_or(PRUNE_EVERY, |since| since + inserted);
        if since >= PRUNE_EVERY {
            store::prune(&transaction, now)?;
        }
        transaction.commit()?;
        pending.since_prune = Some(if since >= PRUNE_EVERY { 0 } else { since });
        *self = pending;
        Ok(())
    }

    fn latest(&self, tab: &str) -> Option<&LastVisit> {
        self.last.iter().find(|last| last.tab == tab)
    }

    fn remember(&mut self, tab: &str, url: &str, id: i64, visited_at: i64) {
        self.last.retain(|last| last.tab != tab);
        if self.last.len() == MAX_TABS_TRACKED {
            self.last.pop_front();
        }
        self.last.push_back(LastVisit {
            tab: tab.to_owned(),
            url: url.to_owned(),
            id,
            visited_at,
        });
    }
}
