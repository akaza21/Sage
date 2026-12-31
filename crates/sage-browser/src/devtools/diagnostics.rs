use std::collections::VecDeque;

use crate::{BrowserFailure, ConsoleEntry, NetworkEntry, redact_console, redact_url};
use sage_core::limits::BROWSER_LIMITS;
use sage_core::text::clip_utf8;

#[derive(Debug, Default)]
pub struct DiagnosticRings {
    console: Ring<ConsoleEntry>,
    network: Ring<NetworkEntry>,
    suspended: bool,
}

impl DiagnosticRings {
    pub fn resumed(&self) -> Self {
        Self {
            console: self.console.emptied(),
            network: self.network.emptied(),
            suspended: false,
        }
    }

    pub fn is_suspended(&self) -> bool {
        self.suspended
    }

    pub fn suspend(&mut self) {
        *self = Self {
            suspended: true,
            ..self.resumed()
        };
    }

    pub fn buffered_entry_count(&self) -> usize {
        self.console.entries.len() + self.network.entries.len()
    }

    pub fn clear_console(&mut self) {
        self.console.entries.clear();
    }

    pub fn push_console(&mut self, level: &str, text: &str) {
        if !self.suspended {
            self.console.push(|cursor| ConsoleEntry {
                cursor,
                level: clipped(redact_console(level), BROWSER_LIMITS.diagnostic_level_bytes),
                text: clipped(redact_console(text), BROWSER_LIMITS.diagnostic_text_bytes),
            });
        }
    }

    pub(crate) fn push_network(&mut self, method: &str, url: &str, status: u16) {
        if !self.suspended {
            self.network.push(|cursor| NetworkEntry {
                cursor,
                method: clipped(redact_console(method), BROWSER_LIMITS.key_bytes),
                url: clipped(redact_url(url), BROWSER_LIMITS.url_bytes),
                status,
            });
        }
    }

    pub fn console(
        &self,
        cursor: Option<u64>,
        limit: usize,
    ) -> Result<(u64, Vec<ConsoleEntry>), BrowserFailure> {
        self.console.page(cursor, limit, |entry| entry.cursor)
    }

    pub fn network(
        &self,
        cursor: Option<u64>,
        limit: usize,
    ) -> Result<(u64, Vec<NetworkEntry>), BrowserFailure> {
        self.network.page(cursor, limit, |entry| entry.cursor)
    }
}

fn clipped(text: String, max_bytes: usize) -> String {
    clip_utf8(&text, max_bytes).to_owned()
}

#[derive(Debug)]
struct Ring<T> {
    entries: VecDeque<T>,
    newest: u64,
}

impl<T> Default for Ring<T> {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            newest: 0,
        }
    }
}

impl<T: Clone> Ring<T> {
    fn emptied(&self) -> Self {
        Self {
            newest: self.newest,
            ..Self::default()
        }
    }

    fn push(&mut self, entry: impl FnOnce(u64) -> T) {
        let Some(cursor) = self.newest.checked_add(1) else {
            self.entries.clear();
            return;
        };
        self.newest = cursor;
        self.entries.push_back(entry(cursor));
        if self.entries.len() > BROWSER_LIMITS.diagnostic_entries {
            self.entries.pop_front();
        }
    }

    fn page(
        &self,
        cursor: Option<u64>,
        limit: usize,
        identity: impl Fn(&T) -> u64,
    ) -> Result<(u64, Vec<T>), BrowserFailure> {
        if limit == 0 {
            return Err(BrowserFailure::InvalidRequest);
        }
        if limit > BROWSER_LIMITS.diagnostic_entries {
            return Err(BrowserFailure::Capacity);
        }
        let oldest = self.entries.front().map(|first| identity(first) - 1);
        let after = cursor.or(oldest).unwrap_or(self.newest);
        if after > self.newest {
            return Err(BrowserFailure::InvalidRequest);
        }
        if oldest.is_some_and(|oldest| after < oldest) {
            return Err(BrowserFailure::Capacity);
        }
        let entries = self
            .entries
            .iter()
            .filter(|entry| identity(entry) > after)
            .take(limit)
            .cloned()
            .collect::<Vec<_>>();
        let next = entries.last().map_or(after, identity);
        Ok((next, entries))
    }
}
