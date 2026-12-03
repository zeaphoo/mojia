//! 极简 LRU 缓存（缩略图、以后的 favicon 都用它）。
//!
//! 只做一件事：容量满了淘汰"最久没被访问过"的那个。不引入 `lru` crate ——
//! 这里就 60 行，带测试，比多一个依赖省心。

use std::collections::HashMap;
use std::hash::Hash;

pub struct LruCache<K, V> {
    capacity: usize,
    map: HashMap<K, (V, u64)>,
    tick: u64,
}

impl<K: Eq + Hash + Clone, V> LruCache<K, V> {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            map: HashMap::new(),
            tick: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// 命中就"刷新"它的时间戳（这才是 LRU 的 L）
    pub fn get(&mut self, key: &K) -> Option<&V> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.map.get_mut(key)?;
        entry.1 = tick;
        Some(&entry.0)
    }

    pub fn insert(&mut self, key: K, value: V) {
        if self.capacity == 0 {
            return;
        }
        self.tick += 1;
        let tick = self.tick;
        self.map.insert(key, (value, tick));
        self.evict();
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.map.remove(key).map(|(value, _)| value)
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }

    /// 保留满足条件的条目（换页/关标签时清理用）
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        self.map.retain(|key, (value, _)| keep(key, value));
    }

    fn evict(&mut self) {
        while self.map.len() > self.capacity {
            let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, (_, tick))| *tick)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.map.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserts_and_gets() {
        let mut cache: LruCache<u64, &str> = LruCache::new(2);
        cache.insert(1, "a");
        assert_eq!(cache.get(&1), Some(&"a"));
        assert_eq!(cache.get(&2), None);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn evicts_least_recently_used() {
        let mut cache: LruCache<u64, u8> = LruCache::new(2);
        cache.insert(1, 10);
        cache.insert(2, 20);
        // 碰一下 1，让 2 变成"最久没用"
        assert!(cache.get(&1).is_some());
        cache.insert(3, 30);
        assert!(cache.get(&2).is_none(), "2 应该被淘汰");
        assert!(cache.get(&1).is_some());
        assert!(cache.get(&3).is_some());
    }

    #[test]
    fn zero_capacity_stores_nothing() {
        let mut cache: LruCache<u64, u8> = LruCache::new(0);
        cache.insert(1, 1);
        assert!(cache.is_empty());
    }

    #[test]
    fn overwrite_counts_as_touch() {
        let mut cache: LruCache<u64, &str> = LruCache::new(2);
        cache.insert(1, "a");
        cache.insert(2, "b");
        cache.insert(1, "a2");
        cache.insert(3, "c");
        assert!(cache.get(&2).is_none());
        assert_eq!(cache.get(&1), Some(&"a2"));
    }

    #[test]
    fn remove_and_retain() {
        let mut cache: LruCache<u64, u8> = LruCache::new(4);
        for key in 1..=4 {
            cache.insert(key, key as u8);
        }
        assert_eq!(cache.remove(&2), Some(2));
        cache.retain(|key, _| key % 2 == 1);
        assert!(cache.get(&1).is_some());
        assert!(cache.get(&3).is_some());
        assert!(cache.get(&4).is_none());
        cache.clear();
        assert!(cache.is_empty());
    }
}
