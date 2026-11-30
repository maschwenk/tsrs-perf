use crate::P;
use crate::ptr::{AllocCx, Ptr};
use rustc_hash::FxHashMap;
use std::cell::{Cell, RefCell};

// Links store
//
// Values are arena-allocated and returned as `Ptr<'a, V>`; callers mutate them through `Cell` fields.
// `LinkStore` is the store of values that live until the process ends (`'a = 'static`); `LinkStoreIn<'a, ..>` holds
// values of a shorter region, allocated through that region's context (`get_in`).
pub struct LinkStoreIn<'a, K: 'a, V: 'a> {
    entries: RefCell<FxHashMap<Ptr<'a, K>, Ptr<'a, V>>>,
    /// Values go to the thread's scratch region (`P::new_scratch`): the store of an object that dies with it.
    scratch: bool,
}

pub type LinkStore<K, V> = LinkStoreIn<'static, K, V>;

impl<K, V> Default for LinkStoreIn<'_, K, V> {
    fn default() -> Self {
        LinkStoreIn { entries: RefCell::new(FxHashMap::default()), scratch: false }
    }
}

impl<K, V> LinkStoreIn<'_, K, V> {
    /// A store whose values are allocated in the thread's scratch region when one is entered (see `scratch`).
    pub fn new_scratch(scratch: bool) -> Self {
        LinkStoreIn { entries: RefCell::new(FxHashMap::default()), scratch }
    }

    /// Forgets every entry (and releases the table, so no stale entry stays in its memory).
    pub fn clear(&self) {
        *self.entries.borrow_mut() = FxHashMap::default();
    }
}

impl<K: 'static, V: Default + 'static> LinkStore<K, V> {
    pub fn get(&self, key: P<K>) -> P<V> {
        if let Some(&value) = self.entries.borrow().get(&key) {
            return value;
        }
        let value = P::new_in(self.scratch, V::default());
        self.entries.borrow_mut().insert(key, value);
        value
    }
}

impl<'a, K: 'a, V: Default + 'a> LinkStoreIn<'a, K, V> {
    /// `get`, allocating a missing value through `cx`.
    pub fn get_in(&self, cx: impl AllocCx<'a>, key: Ptr<'a, K>) -> Ptr<'a, V> {
        if let Some(&value) = self.entries.borrow().get(&key) {
            return value;
        }
        let value = cx.alloc(V::default());
        self.entries.borrow_mut().insert(key, value);
        value
    }
}

impl<'a, K: 'a, V: 'a> LinkStoreIn<'a, K, V> {
    pub fn has(&self, key: Ptr<'a, K>) -> bool {
        self.entries.borrow().contains_key(&key)
    }

    pub fn try_get(&self, key: Ptr<'a, K>) -> Option<Ptr<'a, V>> {
        self.entries.borrow().get(&key).copied()
    }
}

const LINK_PAGE_SHIFT: u64 = 8;
pub const LINK_PAGE_SIZE: usize = 1 << LINK_PAGE_SHIFT;
const LINK_PAGE_MASK: u64 = LINK_PAGE_SIZE as u64 - 1;
const MAX_PAGE_COUNT: u64 = 65536;

// Implements a sparse-array-like structure for storing elements keyed by dense uint64 keys. Pages hold
// optional handles to separately allocated values, so an untouched slot has no links and existing links keep
// their address as pages and the index grow. The map preserves support for keys outside the dense range.
pub struct PagedLinkStoreIn<'a, V: 'a> {
    page_map: RefCell<FxHashMap<u64, &'a [Cell<Option<Ptr<'a, V>>>]>>,
    page_list: RefCell<Vec<Option<&'a [Cell<Option<Ptr<'a, V>>>]>>>,
}

pub type PagedLinkStore<V> = PagedLinkStoreIn<'static, V>;

impl<V> Default for PagedLinkStoreIn<'_, V> {
    fn default() -> Self {
        PagedLinkStoreIn {
            page_map: RefCell::new(FxHashMap::default()),
            page_list: RefCell::new(Vec::new()),
        }
    }
}

impl<V: Default + 'static> PagedLinkStore<V> {
    fn new_page() -> &'static [Cell<Option<P<V>>>] {
        crate::alloc_vec(std::iter::repeat_with(|| Cell::new(None)).take(LINK_PAGE_SIZE).collect())
    }

    pub fn get(&self, key: u64) -> P<V> {
        let slot = self.slot(key, Self::new_page);
        if let Some(value) = slot.get() {
            return value;
        }
        let value = P::new(V::default());
        slot.set(Some(value));
        value
    }
}

impl<'a, V: Default + 'a> PagedLinkStoreIn<'a, V> {
    /// `get`, allocating a missing page and value through `cx`.
    pub fn get_in(&self, cx: impl AllocCx<'a>, key: u64) -> Ptr<'a, V> {
        let slot = self.slot(key, || {
            cx.alloc_vec(std::iter::repeat_with(|| Cell::new(None)).take(LINK_PAGE_SIZE).collect())
        });
        if let Some(value) = slot.get() {
            return value;
        }
        let value = cx.alloc(V::default());
        slot.set(Some(value));
        value
    }
}

impl<'a, V: 'a> PagedLinkStoreIn<'a, V> {
    /// The slot of `key`, creating its page with `new_page` when missing.
    #[inline]
    fn slot(
        &self,
        key: u64,
        new_page: impl FnOnce() -> &'a [Cell<Option<Ptr<'a, V>>>],
    ) -> &'a Cell<Option<Ptr<'a, V>>> {
        let page_index = key >> LINK_PAGE_SHIFT;
        let page = if page_index < MAX_PAGE_COUNT {
            let mut list = self.page_list.borrow_mut();
            if page_index as usize >= list.len() {
                // Grow the length of the list to pageIndex+1
                list.resize(page_index as usize + 1, None);
            }
            if let Some(page) = list[page_index as usize] {
                page
            } else {
                let page = new_page();
                list[page_index as usize] = Some(page);
                page
            }
        } else {
            let mut map = self.page_map.borrow_mut();
            *map.entry(page_index).or_insert_with(new_page)
        };
        &page[(key & LINK_PAGE_MASK) as usize]
    }

    pub fn has(&self, key: u64) -> bool {
        self.try_get(key).is_some()
    }

    pub fn try_get(&self, key: u64) -> Option<Ptr<'a, V>> {
        let page_index = key >> LINK_PAGE_SHIFT;
        let page = if page_index < MAX_PAGE_COUNT {
            self.page_list.borrow().get(page_index as usize).copied().flatten()
        } else {
            self.page_map.borrow().get(&page_index).copied()
        };
        let page = page?;
        page[(key & LINK_PAGE_MASK) as usize].get()
    }
}
