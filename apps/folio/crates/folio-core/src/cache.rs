//! A bitmap cache bounded by bytes. When it's over budget it lets go of what is farthest from
//! the reader first (the caller says how far each entry is), the least recently used among
//! equals, down to a little under budget so it doesn't evict on every insert. Everything that
//! leaves is handed back, so the app can release its GPU texture (`Window::drop_image`).

use std::collections::HashMap;
use std::hash::Hash;

/// Evicting stops at this share of the budget
const LOW_WATER: f64 = 0.9;

struct Entry<V> {
    value: V,
    bytes: usize,
    used: u64,
}

pub struct Cache<K, V> {
    map: HashMap<K, Entry<V>>,
    bytes: usize,
    budget: usize,
    clock: u64,
}

impl<K: Eq + Hash + Clone, V> Cache<K, V> {
    pub fn new(budget: usize) -> Self {
        Cache { map: HashMap::new(), bytes: 0, budget, clock: 0 }
    }

    pub fn budget(&self) -> usize {
        self.budget
    }

    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn over_budget(&self) -> bool {
        self.bytes > self.budget
    }

    pub fn contains(&self, k: &K) -> bool {
        self.map.contains_key(k)
    }

    /// Look without counting it as a use
    pub fn peek(&self, k: &K) -> Option<&V> {
        self.map.get(k).map(|e| &e.value)
    }

    /// Look, and mark it used now
    pub fn get(&mut self, k: &K) -> Option<&V> {
        self.clock += 1;
        let now = self.clock;
        self.map.get_mut(k).map(|e| {
            e.used = now;
            &e.value
        })
    }

    /// Add (or replace) an entry; the replaced value comes back
    pub fn insert(&mut self, k: K, value: V, bytes: usize) -> Option<V> {
        self.clock += 1;
        self.bytes += bytes;
        let old = self.map.insert(k, Entry { value, bytes, used: self.clock })?;
        self.bytes -= old.bytes;
        Some(old.value)
    }

    pub fn remove(&mut self, k: &K) -> Option<V> {
        let e = self.map.remove(k)?;
        self.bytes -= e.bytes;
        Some(e.value)
    }

    /// Drop everything `keep` says no to
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) -> Vec<V> {
        let gone: Vec<K> = self.map.keys().filter(|k| !keep(k)).cloned().collect();
        gone.iter().filter_map(|k| self.remove(k)).collect()
    }

    /// If over budget, drop entries, farthest (`distance`) first, until under the low-water mark
    pub fn evict(&mut self, distance: impl Fn(&K) -> f64) -> Vec<V> {
        if !self.over_budget() {
            return Vec::new();
        }
        let target = (self.budget as f64 * LOW_WATER) as usize;
        let mut order: Vec<(f64, u64, K)> = self.map.iter().map(|(k, e)| (distance(k), e.used, k.clone())).collect();
        // Farthest first; among equals the least recently used first
        order.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut out = Vec::new();
        for (_, _, k) in order {
            if self.bytes <= target {
                break;
            }
            if let Some(v) = self.remove(&k) {
                out.push(v);
            }
        }
        out
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.map.keys()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.map.iter().map(|(k, e)| (k, &e.value))
    }

    /// Empty it, handing everything back
    pub fn drain(&mut self) -> Vec<V> {
        self.bytes = 0;
        self.map.drain().map(|(_, e)| e.value).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_add_up_through_insert_replace_and_remove() {
        let mut c: Cache<u32, &str> = Cache::new(1000);
        assert_eq!(c.insert(1, "a", 100), None);
        assert_eq!(c.insert(2, "b", 200), None);
        assert_eq!(c.bytes(), 300);
        assert_eq!(c.insert(1, "a2", 50), Some("a"), "replacing hands the old one back");
        assert_eq!(c.bytes(), 250);
        assert_eq!(c.remove(&2), Some("b"));
        assert_eq!(c.bytes(), 50);
        assert_eq!(c.remove(&2), None);
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn under_budget_nothing_is_evicted() {
        let mut c: Cache<u32, u32> = Cache::new(1000);
        for i in 0..10 {
            c.insert(i, i, 100);
        }
        assert!(c.evict(|k| *k as f64).is_empty());
    }

    #[test]
    fn eviction_takes_the_farthest_first_down_to_the_low_water_mark() {
        // Pages 0..20 around a reader at page 10, 100 bytes each, budget 1000
        let mut c: Cache<i32, i32> = Cache::new(1000);
        for p in 0..20 {
            c.insert(p, p, 100);
        }
        let gone = c.evict(|p| (p - 10).abs() as f64);
        assert_eq!(c.bytes(), 900, "down to 90 % of the budget");
        assert_eq!(gone.len(), 11);
        // What's left is the nine pages nearest the reader
        let mut left: Vec<i32> = c.keys().copied().collect();
        left.sort();
        assert_eq!(left, vec![6, 7, 8, 9, 10, 11, 12, 13, 14]);
        assert!(gone.contains(&0) && gone.contains(&19));
    }

    #[test]
    fn among_equals_the_least_recently_used_goes() {
        let mut c: Cache<u32, u32> = Cache::new(250);
        c.insert(1, 1, 100);
        c.insert(2, 2, 100);
        c.insert(3, 3, 100);
        c.get(&1); // 2 is now the oldest
        let gone = c.evict(|_| 0.);
        assert_eq!(gone, vec![2], "one is enough to get under 225");
        assert!(c.contains(&1));
        assert!(c.peek(&1).is_some());
    }

    #[test]
    fn retain_and_drain_hand_everything_back() {
        let mut c: Cache<u32, u32> = Cache::new(10_000);
        for i in 0..6 {
            c.insert(i, i * 10, 10);
        }
        let mut gone = c.retain(|k| k % 2 == 0);
        gone.sort();
        assert_eq!(gone, vec![10, 30, 50]);
        assert_eq!(c.bytes(), 30);
        let mut rest = c.drain();
        rest.sort();
        assert_eq!(rest, vec![0, 20, 40]);
        assert_eq!((c.bytes(), c.len()), (0, 0));
    }
}
