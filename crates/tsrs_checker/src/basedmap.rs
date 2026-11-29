//! Shared graph (`tsrs_core::sharedgraph`): a fork's interning map over the frozen seed's.
//!
//! A lookup tries the fork's own map, then the seed's (read only: the seed checker is frozen and never
//! written again); inserts go to the fork's own map; a removed key that the seed holds is remembered so
//! the seed's entry stays hidden. Without a base (the switch off, or the seed itself) it is the plain map
//! plus one `None` test per miss.

use std::hash::Hash;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::packedmap::{PackedKey, PackedMap};

pub struct BasedIn<'c, M: 'c, K: 'c = ()> {
    pub(crate) own: M,
    base: Option<&'c M>,
    /// Keys removed from the fork that the base may hold (only maps with `remove`).
    removed: FxHashSet<K>,
}
pub type Based<M, K = ()> = BasedIn<'static, M, K>;

impl<'c, M: Default, K> Default for BasedIn<'c, M, K> {
    fn default() -> Self {
        BasedIn { own: M::default(), base: None, removed: FxHashSet::default() }
    }
}

impl<'c, M: Default, K> BasedIn<'c, M, K> {
    /// An empty map that reads through to `base`'s (a frozen seed's) own map.
    pub(crate) fn over(base: &'c Based<M, K>) -> Self {
        BasedIn { own: M::default(), base: Some(&base.own), removed: FxHashSet::default() }
    }
}

impl<'c, K: PackedKey, V: Copy> BasedIn<'c, PackedMap<K, V>> {
    #[inline]
    pub(crate) fn get(&self, key: &K) -> Option<V> {
        match self.own.get(key) {
            Some(v) => Some(v),
            None => self.base.filter(|_| tsrs_core::sharedgraph::COMPILED_IN)?.get(key),
        }
    }

    #[inline]
    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.own.insert(key, value)
    }
}

#[expect(
    clippy::implicit_hasher,
    reason = "The API deliberately accepts only FxHashMap, as required by the workspace hashing policy."
)]
impl<'c, K: Hash + Eq + Clone, V> BasedIn<'c, FxHashMap<K, V>, K> {
    #[inline]
    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        match self.own.get(key) {
            Some(v) => Some(v),
            None => self.base_get(key),
        }
    }

    /// The base's entry for `key`, unless the fork removed it.
    #[inline]
    pub(crate) fn base_get(&self, key: &K) -> Option<&'c V> {
        let b = self.base.filter(|_| tsrs_core::sharedgraph::COMPILED_IN)?;
        if !self.removed.is_empty() && self.removed.contains(key) {
            return None;
        }
        b.get(key)
    }

    #[inline]
    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    #[inline]
    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        if !self.removed.is_empty() {
            self.removed.remove(&key);
        }
        self.own.insert(key, value)
    }

    pub(crate) fn remove(&mut self, key: &K) -> Option<V> {
        if self
            .base
            .filter(|_| tsrs_core::sharedgraph::COMPILED_IN)
            .is_some_and(|b| b.contains_key(key))
        {
            self.removed.insert(key.clone());
        }
        self.own.remove(key)
    }
}
