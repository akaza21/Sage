pub(crate) use crate::error::NavigationError;

pub const MAX_BROWSER_HISTORY: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub enum HistoryFinish {
    NewVisit,
    Traversed,
    Retry(String),
}

#[derive(Default)]
pub struct BrowserHistory {
    entries: Vec<String>,
    cursor: Option<usize>,
    pending: Option<(usize, String)>,
    active: Option<(u64, usize, bool)>,
    native_diverged: bool,
    retry_available: bool,
    failed: bool,
}

impl BrowserHistory {
    pub fn recent(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().rev().map(String::as_str)
    }

    pub fn bounds(&self) -> (bool, bool) {
        (
            self.cursor.is_some_and(|cursor| cursor > 0),
            self.cursor
                .is_some_and(|cursor| cursor + 1 < self.entries.len()),
        )
    }

    pub fn start(&mut self, navigation_id: u64, url: &str) {
        self.active = self
            .pending
            .take()
            .map(|(index, target)| (navigation_id, index, target == url));
    }

    pub fn finish(&mut self, navigation_id: u64, url: Option<&str>) -> HistoryFinish {
        if let Some((id, index, matched_start)) = self.active.take()
            && id == navigation_id
        {
            let target = self.entries[index].clone();
            if matched_start && url == Some(target.as_str()) {
                self.cursor = Some(index);
                self.retry_available = false;
                return HistoryFinish::Traversed;
            }
            return match self.retry_or_fail(index, target) {
                Some(retry) => HistoryFinish::Retry(retry),
                None => HistoryFinish::Traversed,
            };
        }
        if let Some(url) = url {
            self.append(url);
        }
        HistoryFinish::NewVisit
    }

    pub(crate) fn same_document(&mut self, url: &str) -> HistoryFinish {
        if let Some((index, target)) = self.pending.take() {
            if target == url {
                self.cursor = Some(index);
                self.retry_available = false;
                return HistoryFinish::Traversed;
            }
            return match self.retry_or_fail(index, target) {
                Some(retry) => HistoryFinish::Retry(retry),
                None => HistoryFinish::Traversed,
            };
        }
        self.append(url);
        HistoryFinish::NewVisit
    }

    pub(crate) fn pending_target_is(&self, url: &str) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|(_, target)| target == url)
    }

    pub fn native_aligned(&self) -> bool {
        !self.native_diverged
    }

    pub(crate) fn mark_native_diverged(&mut self) {
        self.native_diverged = true;
        self.retry_available = false;
    }

    fn retry_or_fail(&mut self, index: usize, target: String) -> Option<String> {
        self.native_diverged = true;
        if self.retry_available {
            self.retry_available = false;
            self.pending = Some((index, target.clone()));
            Some(target)
        } else {
            self.pending = None;
            self.failed = true;
            None
        }
    }

    pub fn abandon(&mut self, navigation_id: u64) {
        if self.active.is_some_and(|(id, _, _)| id == navigation_id) {
            self.active = None;
            self.pending = None;
            self.retry_available = false;
        }
    }

    pub(crate) fn take_failure(&mut self) -> bool {
        std::mem::take(&mut self.failed)
    }

    pub fn append(&mut self, url: &str) {
        if self
            .cursor
            .and_then(|cursor| self.entries.get(cursor))
            .is_some_and(|current| current == url)
        {
            return;
        }
        if let Some(cursor) = self.cursor {
            self.entries.truncate(cursor + 1);
        }
        self.entries.push(url.to_owned());
        if self.entries.len() > MAX_BROWSER_HISTORY {
            self.entries.remove(0);
        }
        self.cursor = Some(self.entries.len() - 1);
    }

    pub fn traverse(&mut self, direction: i8) -> Result<String, NavigationError> {
        use NavigationError::Unavailable as U;
        if self.pending.is_some() {
            return Err(NavigationError::Busy);
        }
        let cursor = self.cursor.ok_or(U("browser history is empty"))?;
        let next = cursor
            .checked_add_signed(isize::from(direction))
            .filter(|next| *next < self.entries.len())
            .ok_or(U("browser history boundary reached"))?;
        let target = self.entries[next].clone();
        self.pending = Some((next, target.clone()));
        self.retry_available = true;
        self.failed = false;
        Ok(target)
    }

    pub fn cancel_traversal(&mut self) {
        self.pending = None;
        self.active = None;
        self.retry_available = false;
    }

    pub fn current(&self) -> Option<&str> {
        self.cursor
            .and_then(|idx| self.entries.get(idx))
            .map(String::as_str)
    }

    pub fn snapshot(&self) -> (Vec<String>, Option<usize>) {
        (self.entries.clone(), self.cursor)
    }

    pub fn restore(&mut self, mut entries: Vec<String>, cursor: Option<usize>) {
        if entries.len() > MAX_BROWSER_HISTORY {
            let drop_n = entries.len() - MAX_BROWSER_HISTORY;
            entries.drain(0..drop_n);
            self.cursor = cursor.map(|c| c.saturating_sub(drop_n));
        } else {
            self.cursor = cursor;
        }
        self.entries = entries;
        if self.entries.is_empty() {
            self.cursor = None;
        } else {
            let last = self.entries.len() - 1;
            self.cursor = Some(self.cursor.unwrap_or(last).min(last));
        }
        self.cancel_traversal();
        self.native_diverged = false;
        self.failed = false;
    }

    pub fn step(&mut self, direction: i8) -> Option<String> {
        let cursor = self.cursor?;
        let next = cursor
            .checked_add_signed(isize::from(direction))
            .filter(|n| *n < self.entries.len())?;
        self.cursor = Some(next);
        self.entries.get(next).cloned()
    }
}
