//! Arm C core ("honest leak"): the only module of the arm with `unsafe`.
//!
//! `P<T>` is a 32-bit handle (offset from a constant base in 8-byte units), `get` returns `&'static T`. That is true
//! for the thread arenas, which are never freed. Regions (file versions, programs, scratch) are freed only by
//! `unsafe fn Region::free`, whose contract is the whole program's promise that no handle or reference into the
//! region is used afterwards. There is no `Drop` free: dropping a `Region` leaks it (by the parent's ruling of 07:05
//! UTC, a safe `Drop` that frees storage reachable through a safe `&'static` is unsound; see fixtures/).
//!
//! Auto traits: `P<T>` is `PhantomData<&'static T>`, so it is `Send + Sync` exactly when `T: Sync`. No decree.

use std::cell::Cell;
use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub const UNIT_SHIFT: u32 = 3;
/// 2^32 units of 8 bytes.
const RESERVE: usize = 1 << (32 + UNIT_SHIFT);
const CHUNK: usize = if cfg!(miri) { 32 << 10 } else { 1 << 20 };
/// The Miri test base's size (1 MiB): chunks are handed out below it.
const MIRI_RESERVE_LIMIT: usize = 1 << 20;
/// The first chunk is never handed out, so no handle is 0.
const FIRST: usize = CHUNK;
#[cfg(not(miri))]
const BASE_ADDR: usize = 0x4001_0000_0000;
#[cfg(miri)]
const MIRI_RESERVE: usize = 1 << 20;

#[cfg(miri)]
static MIRI_BASE: std::sync::atomic::AtomicPtr<u8> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// The reservation's start. Shipped: a constant address (an add per dereference, no load). Miri: a real allocation
/// whose provenance every handle dereference keeps (strict provenance; no exposed-address round trip).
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

struct Chunks {
    next: usize,
    free: Vec<usize>,
}

static CHUNKS: Mutex<Chunks> = Mutex::new(Chunks { next: FIRST, free: Vec::new() });
static RESERVED: std::sync::Once = std::sync::Once::new();

fn reserve() {
    RESERVED.call_once(|| {
        #[cfg(not(miri))]
        {
            // SAFETY (boundary): an anonymous read-write mapping of address space at a fixed address that no other
            // mapping uses (MAP_FIXED_NOREPLACE fails rather than replace one); never unmapped.
            let p = unsafe {
                libc::mmap(
                    BASE_ADDR as *mut libc::c_void,
                    RESERVE,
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
            let layout = std::alloc::Layout::from_size_align(MIRI_RESERVE, 4096).unwrap();
            // A test base with real provenance: a zeroed heap block stands in for the mapping.
            let p = std::alloc::System.alloc_zeroed_block(layout);
            MIRI_BASE.store(p, Ordering::Relaxed);
        }
    });
}

#[cfg(miri)]
trait AllocZeroed {
    fn alloc_zeroed_block(&self, l: std::alloc::Layout) -> *mut u8;
}
#[cfg(miri)]
impl AllocZeroed for std::alloc::System {
    fn alloc_zeroed_block(&self, l: std::alloc::Layout) -> *mut u8 {
        // Miri only: `Vec` gives a zeroed block with real provenance and no `unsafe`; leaked (it is the reservation).
        let v: &'static mut [u64] = Box::leak(vec![0u64; l.size() / 8].into_boxed_slice());
        v.as_mut_ptr().cast::<u8>()
    }
}

fn take_chunk() -> usize {
    reserve();
    let mut c = CHUNKS.lock().unwrap();
    if let Some(off) = c.free.pop() {
        return off;
    }
    let off = c.next;
    let limit = if cfg!(miri) { MIRI_RESERVE_LIMIT } else { RESERVE };
    assert!(off + CHUNK <= limit, "reservation exhausted");
    c.next += CHUNK;
    off
}

fn give_chunks(offs: &[usize]) {
    CHUNKS.lock().unwrap().free.extend_from_slice(offs);
}

/// A bump allocator over chunks of the reservation. Its chunks are reused only through `Region::free` (unsafe).
///
/// Its fields are atomics only so that a `Region` can move between threads; one thread bumps it at a time (the
/// thread's own arena, or a region entered through `&mut`), so relaxed loads and stores suffice.
pub struct Bump {
    cur: AtomicUsize,
    end: AtomicUsize,
    chunks: Mutex<Vec<usize>>,
}

impl Bump {
    const fn new() -> Bump {
        Bump { cur: AtomicUsize::new(0), end: AtomicUsize::new(0), chunks: Mutex::new(Vec::new()) }
    }

    #[cold]
    #[inline(never)]
    fn refill(&self, size: usize) -> usize {
        assert!(size <= CHUNK, "object larger than a chunk");
        let off = take_chunk();
        self.chunks.lock().unwrap().push(off);
        self.cur.store(off + size, Ordering::Relaxed);
        self.end.store(off + CHUNK, Ordering::Relaxed);
        off
    }

    /// The offset of `size` fresh bytes, 8-aligned, never 0.
    #[inline(always)]
    fn bump(&self, size: usize) -> usize {
        let off = self.cur.load(Ordering::Relaxed);
        if off + size > self.end.load(Ordering::Relaxed) {
            return self.refill(size);
        }
        self.cur.store(off + size, Ordering::Relaxed);
        off
    }

    #[inline(always)]
    fn alloc<T>(&self, v: T) -> P<T> {
        const { assert!(std::mem::align_of::<T>() <= 8 && !std::mem::needs_drop::<T>()) };
        let off = self.bump(std::mem::size_of::<T>().next_multiple_of(8));
        // SAFETY: `off` names `size_of::<T>()` fresh, 8-aligned bytes of the mapped reservation that no handle refers
        // to (`bump` hands each byte out once per chunk use; a chunk is reused only after `Region::free`, whose
        // contract is that no handle into it is used again). `off >= FIRST > 0`.
        unsafe {
            base().add(off).cast::<T>().write(v);
            P(NonZeroU32::new_unchecked((off >> UNIT_SHIFT) as u32), PhantomData)
        }
    }

    #[inline(always)]
    fn alloc_slice<T: Copy>(&self, items: &[T]) -> PSlice<T> {
        const { assert!(std::mem::align_of::<T>() <= 8) };
        let off = self.bump((std::mem::size_of_val(items)).next_multiple_of(8).max(8));
        // SAFETY: as `alloc`: fresh bytes for `items.len()` values of `T`; the source is a live slice that cannot
        // overlap fresh arena bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(items.as_ptr(), base().add(off).cast::<T>(), items.len());
            PSlice(NonZeroU32::new_unchecked((off >> UNIT_SHIFT) as u32), items.len() as u32, PhantomData)
        }
    }
}

thread_local! {
    static THREAD: &'static Bump = Box::leak(Box::new(Bump::new()));
    static CURRENT: Cell<Option<&'static Bump>> = const { Cell::new(None) };
}

#[inline(always)]
fn current() -> &'static Bump {
    match CURRENT.with(Cell::get) {
        Some(b) => b,
        None => thread_bump(),
    }
}

#[cold]
fn thread_bump() -> &'static Bump {
    let b = THREAD.with(|b| *b);
    CURRENT.with(|c| c.set(Some(b)));
    b
}

/// Handle of an arena value.
#[repr(transparent)]
pub struct P<T: 'static>(NonZeroU32, PhantomData<&'static T>);

impl<T> Clone for P<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for P<T> {}
impl<T> PartialEq for P<T> {
    fn eq(&self, o: &Self) -> bool {
        self.0 == o.0
    }
}
impl<T> Eq for P<T> {}
impl<T> std::hash::Hash for P<T> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.0.hash(h);
    }
}

impl<T> P<T> {
    /// Allocates in the current target: the entered region, else the thread arena.
    #[inline(always)]
    pub fn new(v: T) -> P<T> {
        current().alloc(v)
    }

    #[inline(always)]
    pub fn get(self) -> &'static T {
        // SAFETY: a handle is only made by `Bump::alloc` (fields private, no constructor from bits), so it names a
        // live, initialized `T` at this offset: the thread arena is never freed, and a region's memory is reused only
        // after `Region::free`, whose contract is that no handle into it is used again.
        unsafe { &*base().add((self.0.get() as usize) << UNIT_SHIFT).cast::<T>() }
    }

    /// The handle's bits, for hashing and ordering (no way back: a handle cannot be forged from bits).
    #[inline(always)]
    pub fn key(self) -> u32 {
        self.0.get()
    }
}

impl<T> std::ops::Deref for P<T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        self.get()
    }
}

/// `repr(C)` header then payload: one allocation. The header handle is the same handle (offset 0).
#[repr(C)]
pub struct Headed<H, T> {
    pub head: H,
    pub data: T,
}

impl<H, T> P<Headed<H, T>> {
    #[inline(always)]
    pub fn head(self) -> P<H> {
        P(self.0, PhantomData)
    }
}

/// A header family whose immutable tag says which payload follows it. Implemented once per family, by the module
/// that owns the family's constructors.
///
/// # Safety
/// `tag` and `rare` must return the values stored at construction and never change; for every `T: Payload<Self>`, a
/// header with tag `T::TAG` must have been allocated only as the `head` of a `Headed<Self, T>`, or, when `rare` is
/// true (and `T: Rare<Self>`), of a `Headed<Self, WithRare<T, T::Tail>>`; no two payload types of one family share a
/// tag.
pub unsafe trait Family: Sized + 'static {
    fn tag(&self) -> u8;
    fn rare(&self) -> bool;
}

/// A payload with a rare tail allocated after it only when set.
pub trait Rare<H: Family>: Payload<H> {
    type Tail: 'static;
}

/// Payload then rare tail; the payload is at the same offset as in `Headed<H, T>`.
#[repr(C)]
pub struct WithRare<T, R> {
    pub data: T,
    pub rare: R,
}

/// A payload of family `H`.
pub trait Payload<H: Family>: Sized + 'static {
    const TAG: u8;
}

impl<H: Family> P<H> {
    /// The payload after this header, if its tag is `T`'s. The check folds into the caller's kind/tag dispatch.
    #[inline(always)]
    pub fn payload<T: Payload<H>>(self) -> Option<&'static T> {
        if self.tag() == T::TAG {
            // SAFETY: the tag is `T::TAG`, so (contract of `Family`) this header is the head of a `Headed<H, T>`.
            Some(unsafe { &(*base().add((self.0.get() as usize) << UNIT_SHIFT).cast::<Headed<H, T>>()).data })
        } else {
            None
        }
    }

    /// The rare tail, if this header has one and its tag is `T`'s.
    #[inline(always)]
    pub fn rare_tail<T: Rare<H>>(self) -> Option<&'static T::Tail> {
        if self.tag() == T::TAG && self.rare() {
            // SAFETY: tag `T::TAG` with the rare bit: the head of a `Headed<H, WithRare<T, T::Tail>>` (`Family`).
            Some(unsafe {
                &(*base().add((self.0.get() as usize) << UNIT_SHIFT).cast::<Headed<H, WithRare<T, T::Tail>>>()).data.rare
            })
        } else {
            None
        }
    }
}

impl<T: Copy> PSlice<std::cell::Cell<T>> {
    /// A fresh slice of cells holding `items` (`Cell<T>` has `T`'s layout), for lists refilled in place. Made
    /// directly: no plain `PSlice<T>` view of the same bytes exists, which would be mutated under a shared reference.
    #[inline(always)]
    pub fn new_cells(items: &[T]) -> PSlice<std::cell::Cell<T>> {
        let s = current().alloc_slice(items);
        PSlice(s.0, s.1, PhantomData)
    }
}

/// An arena slice: handle and length (8 bytes).
pub struct PSlice<T: 'static>(NonZeroU32, u32, PhantomData<&'static [T]>);

impl<T> Clone for PSlice<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for PSlice<T> {}

impl<T: Copy> PSlice<T> {
    #[inline(always)]
    pub fn new(items: &[T]) -> PSlice<T> {
        current().alloc_slice(items)
    }
}

impl<T> PSlice<T> {
    #[inline(always)]
    pub fn get(self) -> &'static [T] {
        // SAFETY: made only by `alloc_slice` (fields private) for `self.1` initialized values at this offset, live as
        // for `P::get`.
        unsafe { std::slice::from_raw_parts(base().add((self.0.get() as usize) << UNIT_SHIFT).cast::<T>(), self.1 as usize) }
    }
    #[inline(always)]
    pub fn len(self) -> usize {
        self.1 as usize
    }
}

/// An optional handle in an atomic (for objects shared between threads): stores only real handles, so a load is one.
pub struct AtomicP<T: 'static>(AtomicU32, PhantomData<&'static T>);

impl<T> AtomicP<T> {
    pub const fn none() -> AtomicP<T> {
        AtomicP(AtomicU32::new(0), PhantomData)
    }
    #[inline(always)]
    pub fn get(&self) -> Option<P<T>> {
        NonZeroU32::new(self.0.load(Ordering::Relaxed)).map(|h| P(h, PhantomData))
    }
    #[inline(always)]
    pub fn set(&self, v: Option<P<T>>) {
        self.0.store(v.map_or(0, |p| p.0.get()), Ordering::Relaxed);
    }
}

/// A freeable region. Entering it routes `P::new` on this thread to it.
pub struct Region(&'static Bump);

static SPARE_BUMPS: Mutex<Vec<&'static Bump>> = Mutex::new(Vec::new());

impl Region {
    pub fn new() -> Region {
        let b = SPARE_BUMPS.lock().unwrap().pop().unwrap_or_else(|| Box::leak(Box::new(Bump::new())));
        Region(b)
    }

    pub fn enter<R>(&mut self, f: impl FnOnce() -> R) -> R {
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

    /// Gives the region's memory back for reuse.
    ///
    /// # Safety
    /// No handle, slice or reference into this region is used afterwards, by any thread, and the region is not
    /// entered.
    pub unsafe fn free(self) {
        let chunks = std::mem::take(&mut *self.0.chunks.lock().unwrap());
        give_chunks(&chunks);
        self.0.cur.store(0, Ordering::Relaxed);
        self.0.end.store(0, Ordering::Relaxed);
        SPARE_BUMPS.lock().unwrap().push(self.0);
    }
}

impl Default for Region {
    fn default() -> Self {
        Region::new()
    }
}

/// Runs `f` with a scratch region entered, then frees it.
///
/// # Safety
/// Nothing allocated inside `f` is used after it returns.
pub unsafe fn with_scratch<R>(f: impl FnOnce() -> R) -> R {
    let mut r = Region::new();
    let out = r.enter(f);
    // SAFETY: the caller's contract.
    unsafe { r.free() };
    out
}
