//! Arm D-lite core (total stores): any id is safe to dereference.
//!
//! The reservation is mapped read-write for its whole length plus a tail (`SLACK`) and never unmapped, so
//! `base + (id << 3) + size_of::<T>()` is mapped for every `u32` id. Every arena type is a `Row`: valid for every bit
//! pattern, and made only of atomics (a forged or stale id may alias a row another thread is writing, so even
//! initialization is atomic stores; relaxed atomics compile to plain loads and stores on aarch64 and x86-64).
//! A stale id reads whatever row now lives there: a logic bug, never undefined behaviour. Regions are freed safely.

use std::marker::PhantomData;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub const UNIT_SHIFT: u32 = 3;
const RESERVE: usize = 1 << (32 + UNIT_SHIFT);
/// Longest row (bytes) or slice (`u16::MAX` elements of at most 8 bytes) past the last id.
const SLACK: usize = 1 << 20;
const CHUNK: usize = if cfg!(miri) { 32 << 10 } else { 1 << 20 };
/// The Miri test base's size (1 MiB): chunks are handed out below it.
const MIRI_RESERVE_LIMIT: usize = 1 << 20;
const FIRST: usize = CHUNK;
#[cfg(not(miri))]
const BASE_ADDR: usize = 0x4001_0000_0000;
#[cfg(miri)]
const MIRI_RESERVE: usize = 1 << 20;
#[cfg(miri)]
static MIRI_BASE: std::sync::atomic::AtomicPtr<u8> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

#[inline(always)]
fn base() -> *mut u8 {
    #[cfg(not(miri))]
    {
        std::ptr::with_exposed_provenance_mut(BASE_ADDR)
    }
    #[cfg(miri)]
    {
        MIRI_BASE.load(Ordering::Relaxed)
    }
}

static RESERVED: std::sync::Once = std::sync::Once::new();
/// Maps the reservation. Every way to get an id runs it first: `from_bits` and every allocation; ids read from rows
/// exist only after an allocation.
pub fn reserve() {
    RESERVED.call_once(|| {
        #[cfg(not(miri))]
        {
            // SAFETY (boundary): an anonymous read-write mapping at a fixed address no other mapping uses
            // (MAP_FIXED_NOREPLACE); never unmapped.
            let p = unsafe {
                libc::mmap(
                    BASE_ADDR as *mut libc::c_void,
                    RESERVE + SLACK,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE | libc::MAP_FIXED_NOREPLACE,
                    -1,
                    0,
                )
            };
            assert!(p as usize == BASE_ADDR, "reserve");
            let _ = p.cast::<u8>().expose_provenance();
        }
        #[cfg(miri)]
        {
            let v: &'static mut [u64] = Box::leak(vec![0u64; MIRI_RESERVE / 8].into_boxed_slice());
            MIRI_BASE.store(v.as_mut_ptr().cast::<u8>(), Ordering::Relaxed);
        }
    });
}

/// A row type: every bit pattern is a valid value, it is made only of atomics (`UnsafeCell`-based, so shared
/// references to it permit the concurrent atomic stores of other aliases), it has no padding, its size is a multiple
/// of 4 and at most `SLACK`, and its alignment at most 8.
///
/// # Safety
/// As above. (A derive would check it; the lab writes the impls by hand.)
pub unsafe trait Row: Sized + Sync + 'static {}

// SAFETY: each is an atomic integer: any bits, 4 or 8 bytes, no padding.
unsafe impl Row for AtomicU32 {}
// SAFETY: as above.
unsafe impl Row for std::sync::atomic::AtomicU64 {}

impl<T: Row> Slice<T> {
    /// Any bits: safe (the length is cut to 16 bits).
    pub fn from_raw(id: u32, len: u32) -> Slice<T> {
        reserve();
        Slice(AtomicU32::new(id), AtomicU32::new(len & 0xffff), PhantomData)
    }
    /// `from_raw` for bits read from an existing slice (the reservation exists).
    pub(crate) fn from_raw_existing(id: u32, len: u32) -> Slice<T> {
        Slice(AtomicU32::new(id), AtomicU32::new(len & 0xffff), PhantomData)
    }
    pub fn raw(&self) -> (u32, u32) {
        (self.0.load(Ordering::Relaxed), self.1.load(Ordering::Relaxed))
    }
}

/// An id: plain data. Any bits are a valid id.
#[repr(transparent)]
pub struct Id<T: Row>(u32, PhantomData<fn() -> T>);
impl<T: Row> Clone for Id<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: Row> Copy for Id<T> {}
impl<T: Row> PartialEq for Id<T> {
    fn eq(&self, o: &Self) -> bool {
        self.0 == o.0
    }
}
impl<T: Row> Eq for Id<T> {}
impl<T: Row> std::hash::Hash for Id<T> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.0.hash(h);
    }
}

impl<T: Row> Id<T> {
    /// Any bits: safe. Maps the reservation first if nothing has been allocated yet.
    #[inline]
    pub fn from_bits(b: u32) -> Id<T> {
        reserve();
        Id(b, PhantomData)
    }
    #[inline(always)]
    pub const fn bits(self) -> u32 {
        self.0
    }
    /// The same id as another row type (any bits are valid for every row; the reservation exists, `self` does).
    #[inline(always)]
    pub const fn cast<U: Row>(self) -> Id<U> {
        Id(self.0, PhantomData)
    }
    #[inline(always)]
    pub fn get(self) -> &'static T {
        const { assert!(std::mem::size_of::<T>() <= SLACK && std::mem::align_of::<T>() <= 8) };
        // SAFETY: `base + (id << 3)` is in the mapping for every `u32` id with `size_of::<T>()` bytes to spare (SLACK),
        // the mapping is never unmapped, 8-aligned, and every bit pattern is a `T` whose shared references allow
        // concurrent atomic writes (`Row`). An id exists only after `reserve` (see there).
        unsafe { &*base().add((self.0 as usize) << UNIT_SHIFT).cast::<T>() }
    }
}

impl<T: Row> std::ops::Deref for Id<T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        self.get()
    }
}

/// An optional id: 0 is none.
pub struct OptId<T: Row>(AtomicU32, PhantomData<fn() -> T>);
// SAFETY: an atomic `u32`.
unsafe impl<T: Row> Row for OptId<T> {}
impl<T: Row> OptId<T> {
    pub const fn new(v: Option<Id<T>>) -> OptId<T> {
        OptId(AtomicU32::new(match v {
            Some(i) => i.0,
            None => 0,
        }), PhantomData)
    }
    #[inline(always)]
    pub fn get(&self) -> Option<Id<T>> {
        let v = self.0.load(Ordering::Relaxed);
        (v != 0).then_some(Id(v, PhantomData))
    }
    #[inline(always)]
    pub fn set(&self, v: Option<Id<T>>) {
        self.0.store(v.map_or(0, |i| i.0), Ordering::Relaxed);
    }
}

/// An id field that is never none.
pub struct IdCell<T: Row>(AtomicU32, PhantomData<fn() -> T>);
// SAFETY: an atomic `u32`.
unsafe impl<T: Row> Row for IdCell<T> {}
impl<T: Row> IdCell<T> {
    pub const fn new(v: Id<T>) -> IdCell<T> {
        IdCell(AtomicU32::new(v.0), PhantomData)
    }
    #[inline(always)]
    pub fn get(&self) -> Id<T> {
        Id(self.0.load(Ordering::Relaxed), PhantomData)
    }
    #[inline(always)]
    pub fn set(&self, v: Id<T>) {
        self.0.store(v.0, Ordering::Relaxed);
    }
}

/// A slice of rows: id and a `u16` length (any bits: at most `u16::MAX` elements, inside `SLACK`).
pub struct Slice<T: Row>(AtomicU32, AtomicU32, PhantomData<fn() -> T>);
// SAFETY: two atomic `u32`s.
unsafe impl<T: Row> Row for Slice<T> {}
impl<T: Row> Slice<T> {
    #[inline(always)]
    pub fn get(&self) -> &'static [T] {
        let id = self.0.load(Ordering::Relaxed);
        let len = (self.1.load(Ordering::Relaxed) & 0xffff) as usize;
        const { assert!(std::mem::size_of::<T>() <= 8) };
        // SAFETY: as `Id::get`, for `len <= u16::MAX` elements of at most 8 bytes, inside the slack.
        unsafe { std::slice::from_raw_parts(base().add((id as usize) << UNIT_SHIFT).cast::<T>(), len) }
    }
    #[inline(always)]
    pub fn len(&self) -> usize {
        (self.1.load(Ordering::Relaxed) & 0xffff) as usize
    }
    pub fn set(&self, s: &Slice<T>) {
        self.0.store(s.0.load(Ordering::Relaxed), Ordering::Relaxed);
        self.1.store(s.1.load(Ordering::Relaxed), Ordering::Relaxed);
    }
}

struct Chunks {
    next: usize,
    free: Vec<usize>,
}
static CHUNKS: Mutex<Chunks> = Mutex::new(Chunks { next: FIRST, free: Vec::new() });

fn take_chunk() -> usize {
    reserve();
    let mut c = CHUNKS.lock().unwrap();
    if let Some(off) = c.free.pop() {
        return off;
    }
    let off = c.next;
    assert!(off + CHUNK <= if cfg!(miri) { MIRI_RESERVE_LIMIT } else { RESERVE }, "reservation exhausted");
    c.next += CHUNK;
    off
}

/// A bump allocator. Safe to share and to free: allocation hands out offsets, and every byte is a valid row.
pub struct Bump {
    cur: AtomicUsize,
    end: AtomicUsize,
    chunks: Mutex<Vec<usize>>,
}

impl Bump {
    pub const fn new() -> Bump {
        Bump { cur: AtomicUsize::new(0), end: AtomicUsize::new(0), chunks: Mutex::new(Vec::new()) }
    }
    #[cold]
    #[inline(never)]
    fn refill(&self, size: usize) -> usize {
        let off = take_chunk();
        self.chunks.lock().unwrap().push(off);
        self.cur.store(off + size, Ordering::Relaxed);
        self.end.store(off + CHUNK, Ordering::Relaxed);
        off
    }
    #[inline(always)]
    fn bump(&self, size: usize) -> usize {
        let off = self.cur.load(Ordering::Relaxed);
        if off + size > self.end.load(Ordering::Relaxed) {
            return self.refill(size);
        }
        self.cur.store(off + size, Ordering::Relaxed);
        off
    }
    /// A row initialized by `init`, which stores its fields through the shared reference (rows are atomics).
    #[inline(always)]
    pub fn alloc<T: Row>(&self, init: impl FnOnce(&T)) -> Id<T> {
        let off = self.bump(std::mem::size_of::<T>().next_multiple_of(8));
        let id: Id<T> = Id((off >> UNIT_SHIFT) as u32, PhantomData);
        init(id.get());
        id
    }
    /// A slice of `items.len()` rows, each initialized by `init`.
    #[inline(always)]
    pub fn alloc_slice<T: Row, V: Copy>(&self, items: &[V], init: impl Fn(&T, V)) -> (u32, u32) {
        let n = items.len().min(0xffff);
        let off = self.bump((n * std::mem::size_of::<T>()).next_multiple_of(8).max(8));
        let id = (off >> UNIT_SHIFT) as u32;
        let s = Slice::<T>(AtomicU32::new(id), AtomicU32::new(n as u32), PhantomData);
        for (r, &v) in s.get().iter().zip(items) {
            init(r, v);
        }
        (id, n as u32)
    }
    /// Gives the chunks back (safe: a stale id reads a reused row).
    pub fn free(&self) {
        let chunks = std::mem::take(&mut *self.chunks.lock().unwrap());
        CHUNKS.lock().unwrap().free.extend_from_slice(&chunks);
        self.cur.store(0, Ordering::Relaxed);
        self.end.store(0, Ordering::Relaxed);
    }
}

impl<T: Row> Slice<T> {
    pub fn new<V: Copy>(b: &Bump, items: &[V], init: impl Fn(&T, V)) -> Slice<T> {
        let (id, n) = b.alloc_slice(items, init);
        Slice(AtomicU32::new(id), AtomicU32::new(n), PhantomData)
    }
}

thread_local! {
    static THREAD: &'static Bump = Box::leak(Box::new(Bump::new()));
    static CURRENT: std::cell::Cell<Option<&'static Bump>> = const { std::cell::Cell::new(None) };
}

#[inline(always)]
pub fn current() -> &'static Bump {
    match CURRENT.with(std::cell::Cell::get) {
        Some(b) => b,
        None => {
            let b = THREAD.with(|b| *b);
            CURRENT.with(|c| c.set(Some(b)));
            b
        }
    }
}

/// A region: allocations made while entered go to it; `free` is safe.
pub struct Region(&'static Bump);
impl Region {
    pub fn new() -> Region {
        Region(Box::leak(Box::new(Bump::new())))
    }
    pub fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        let prev = CURRENT.with(|c| c.replace(Some(self.0)));
        struct Restore(Option<&'static Bump>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CURRENT.with(|c| c.set(self.0));
            }
        }
        let _r = Restore(prev);
        f()
    }
}
impl Default for Region {
    fn default() -> Self {
        Region::new()
    }
}
impl Drop for Region {
    fn drop(&mut self) {
        self.0.free();
    }
}
