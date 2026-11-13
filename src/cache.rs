//! 小容量向けの単純な LRU。容量は数枚〜十数枚の想定なので O(n) の更新で十分。
//! 値（TextureHandle）が drop されると GPU テクスチャも解放される。

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

pub struct Lru<K, V> {
    cap: usize,
    map: HashMap<K, V>,
    order: VecDeque<K>, // 先頭が最も古い
}

impl<K: Eq + Hash + Clone, V> Lru<K, V> {
    pub fn new(cap: usize) -> Self {
        assert!(cap > 0);
        Self {
            cap,
            map: HashMap::with_capacity(cap),
            order: VecDeque::with_capacity(cap),
        }
    }

    /// 参照し、最近使ったものとして扱う。
    pub fn get(&mut self, k: &K) -> Option<&V> {
        if self.map.contains_key(k) {
            self.touch(k);
        }
        self.map.get(k)
    }

    /// LRU 順序を変えずに参照する。
    pub fn peek(&self, k: &K) -> Option<&V> {
        self.map.get(k)
    }

    pub fn insert(&mut self, k: K, v: V) {
        self.insert_keeping(k, v, |_| false);
    }

    /// 入れて、あふれたら `keep` が false のものから古い順に追い出す。
    /// すべて `keep` なら、通常どおり最も古いものを追い出す（容量は必ず守る）。
    pub fn insert_keeping(&mut self, k: K, v: V, keep: impl Fn(&K) -> bool) {
        if self.map.insert(k.clone(), v).is_some() {
            self.touch(&k);
            return;
        }
        self.order.push_back(k);
        while self.order.len() > self.cap {
            let victim = self.order.iter().position(|key| !keep(key)).unwrap_or(0);
            if let Some(old) = self.order.remove(victim) {
                self.map.remove(&old);
            }
        }
    }

    /// すべて捨てる（テクスチャなら GPU からも解放される）。
    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    fn touch(&mut self, k: &K) {
        if let Some(pos) = self.order.iter().position(|x| x == k)
            && let Some(key) = self.order.remove(pos)
        {
            self.order.push_back(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Lru;

    #[test]
    fn evicts_least_recently_used() {
        let mut c = Lru::new(2);
        c.insert(1, "a");
        c.insert(2, "b");
        assert_eq!(c.get(&1), Some(&"a")); // 1 を最近使用に
        c.insert(3, "c"); // 2 が追い出される
        assert!(c.peek(&2).is_none());
        assert!(c.peek(&1).is_some());
        assert!(c.peek(&3).is_some());
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn insert_keeping_evicts_the_oldest_unkept_entry() {
        let mut c = Lru::new(3);
        c.insert(1, "a");
        c.insert(2, "b");
        c.insert(3, "c");
        // 1 と 3 は残したい → 残したくないものの中で最も古い 2 が追い出される
        c.insert_keeping(4, "d", |k| *k == 1 || *k == 3);
        assert!(c.peek(&2).is_none());
        assert!(c.peek(&1).is_some() && c.peek(&3).is_some() && c.peek(&4).is_some());
        // 入れたもの自身も追い出しの候補になる（残したいものが優先される）
        c.insert_keeping(5, "e", |k| *k != 5);
        assert!(c.peek(&5).is_none());
        assert_eq!(c.len(), 3);
    }

    #[test]
    fn insert_keeping_still_respects_capacity() {
        let mut c = Lru::new(2);
        c.insert(1, "a");
        c.insert(2, "b");
        c.insert_keeping(3, "c", |_| true); // すべて残したくても、最も古い 1 を追い出す
        assert!(c.peek(&1).is_none());
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn reinsert_replaces_value() {
        let mut c = Lru::new(2);
        c.insert(1, "a");
        c.insert(1, "b");
        assert_eq!(c.peek(&1), Some(&"b"));
        assert_eq!(c.len(), 1);
    }
}
