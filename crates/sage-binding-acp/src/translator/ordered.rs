use std::collections::{VecDeque, vec_deque};

#[derive(Debug)]
pub(super) struct Ordered<V>(VecDeque<(String, V)>);

impl<V> Default for Ordered<V> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<V> Ordered<V> {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn iter(&self) -> vec_deque::Iter<'_, (String, V)> {
        self.0.iter()
    }

    pub(super) fn get(&self, key: &str) -> Option<&V> {
        self.iter()
            .find(|(id, _)| id == key)
            .map(|(_, value)| value)
    }

    pub(super) fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        let mut entries = self.0.iter_mut();
        entries.find(|(id, _)| id == key).map(|(_, value)| value)
    }

    pub(super) fn insert(&mut self, key: &str, value: V) {
        match self.get_mut(key) {
            Some(known) => *known = value,
            None => self.0.push_back((key.to_owned(), value)),
        }
    }

    pub(super) fn insert_capped(&mut self, key: &str, value: V, cap: usize) {
        if self.get(key).is_none() {
            while self.0.len() >= cap {
                self.0.pop_front();
            }
        }
        self.insert(key, value);
    }

    pub(super) fn retain(&mut self, mut keep: impl FnMut(&str, &V) -> bool) {
        self.0.retain(|(key, value)| keep(key, value));
    }
}
