//! Bookkeeping for a least-recently-used cache with a byte budget.

use std::collections::HashMap;

#[derive(Debug)]
pub struct LruBudget {
    budget: usize,
    used: usize,
    clock: u64,
    entries: HashMap<String, (usize, u64)>,
}

impl LruBudget {
    pub fn new(budget: usize) -> Self {
        LruBudget {
            budget,
            used: 0,
            clock: 0,
            entries: HashMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.used = 0;
        self.entries.clear();
    }

    pub fn used(&self) -> usize {
        self.used
    }

    pub fn insert(&mut self, name: &str, bytes: usize) {
        self.remove(name);
        self.clock += 1;
        self.used += bytes;
        self.entries.insert(name.to_owned(), (bytes, self.clock));
    }

    pub fn touch(&mut self, name: &str) {
        self.clock += 1;
        if let Some(e) = self.entries.get_mut(name) {
            e.1 = self.clock;
        }
    }

    pub fn remove(&mut self, name: &str) {
        if let Some((bytes, _)) = self.entries.remove(name) {
            self.used -= bytes;
        }
    }

    /// Names to drop, oldest first, to get back within budget. Entries that are
    /// `in_use` hold memory anyway and are kept.
    pub fn evict(&mut self, in_use: impl Fn(&str) -> bool) -> Vec<String> {
        let mut dropped = Vec::new();
        while self.used > self.budget {
            let oldest = self
                .entries
                .iter()
                .filter(|(name, _)| !in_use(name))
                .min_by_key(|(_, e)| e.1)
                .map(|(name, _)| name.clone());
            let Some(name) = oldest else { break };
            self.remove(&name);
            dropped.push(name);
        }
        dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used_and_spares_playing() {
        let mut c = LruBudget::new(100);
        c.insert("a", 40);
        c.insert("b", 40);
        c.touch("a");
        c.insert("c", 40);
        assert_eq!(c.evict(|_| false), ["b"]);
        assert_eq!(c.used(), 80);
        c.insert("huge", 500);
        assert_eq!(c.evict(|n| n == "huge"), ["a", "c"]);
        assert_eq!(c.used(), 500);
        assert_eq!(c.evict(|_| false), ["huge"]);
        assert_eq!(c.used(), 0);
    }
}
