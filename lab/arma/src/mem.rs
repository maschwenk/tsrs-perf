//! Arm A core (session lifetime, the hybrid): the only module of the arm with `unsafe`.
//!
//! - `Ptr<'a, T>`: a 32-bit handle, `get -> &'a T`. Covariant in `'a`.
//! - `Cx<'a>`: where allocations go, and for how long they live: a reference to the bump allocator, invariant in
//!   `'a`, `!Send`. It is the allocation target itself, so a brand can never be routed to another arena by
//!   thread-local state (the nested-TLS misrouting of the 07:05 critique). `Cx::leaked()` is the thread's arena,
//!   never freed: `'static` is simply true there (design C, for immortal storage only).
//! - `Region::scope(|cx| ..)`: reclaimable storage with a fresh brand; freed when the closure returns, and nothing
//!   branded can leave it (the closure is higher-ranked and its result cannot name the brand).
//! - `FileRegion<F>`: reclaimable storage that outlives a scope (a file version shared by programs). Built under a
//!   fresh brand `'f` with a write token `Build<'f>`; read later through `view(&'p self)`, which rebrands to the
//!   borrow `'p`. Writes to shared fields (`AtomicP::set`) need `Build<'a>` of the object's own brand, which only
//!   `FileRegion::build` (fresh `'f`) and `Build::leaked()` (`'static`) mint, so nothing shorter-lived can be stored
//!   into a file through a view. Freed by `Drop`: every view borrows the owner.
//!
//! Module invariants (safe code inside this module relies on them; no `unsafe` token marks them):
//! I1 a `Ptr`/`PSlice` is only made from a fresh allocation of its brand's allocator, or by `view`/`head` from one;
//! I2 a bump allocator's chunks are reused only after it is dropped, and it is dropped only when its brand has ended
//!    (`Region::scope` returns, `FileRegion` drops with no `view` borrow alive, the thread arena never);
//! I3 one thread bumps an allocator at a time (`Cx` is `!Send`; a `FileRegion`'s allocator is unreachable after build).

use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

pub const UNIT_SHIFT: u32 = 3;
const RESERVE: usize = 1 << (32 + UNIT_SHIFT);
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
            // SAFETY (boundary): an anonymous read-write mapping at a fixed address no other mapping uses
            // (MAP_FIXED_NOREPLACE fails rather than replace one); never unmapped.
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
            // A test base with real provenance: a leaked zeroed block stands in for the mapping.
            let v: &'static mut [u64] = Box::leak(vec![0u64; MIRI_RESERVE / 8].into_boxed_slice());
            MIRI_BASE.store(v.as_mut_ptr().cast::<u8>(), Ordering::Relaxed);
        }
    });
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

/// A bump allocator. Atomics only so an owner can move between threads; one thread bumps it at a time (I3).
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
    fn alloc<T>(&self, v: T) -> NonZeroU32 {
        const { assert!(std::mem::align_of::<T>() <= 8 && !std::mem::needs_drop::<T>()) };
        let off = self.bump(std::mem::size_of::<T>().next_multiple_of(8));
        // SAFETY: `off` names `size_of::<T>()` fresh, 8-aligned bytes of the mapped reservation that no handle refers
        // to (`bump` hands each byte out once; chunks are reused only after their allocator is dropped, I2). `off >=
        // FIRST > 0`.
        unsafe {
            base().add(off).cast::<T>().write(v);
            NonZeroU32::new_unchecked((off >> UNIT_SHIFT) as u32)
        }
    }
    #[inline(always)]
    fn alloc_slice<T: Copy>(&self, items: &[T]) -> NonZeroU32 {
        const { assert!(std::mem::align_of::<T>() <= 8) };
        let off = self.bump(std::mem::size_of_val(items).next_multiple_of(8).max(8));
        // SAFETY: as `alloc`, for `items.len()` values; the source is a live slice, disjoint from fresh bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(items.as_ptr(), base().add(off).cast::<T>(), items.len());
            NonZeroU32::new_unchecked((off >> UNIT_SHIFT) as u32)
        }
    }
}

impl Drop for Bump {
    fn drop(&mut self) {
        let chunks = std::mem::take(&mut *self.chunks.lock().unwrap());
        CHUNKS.lock().unwrap().free.extend_from_slice(&chunks);
    }
}

thread_local! {
    static THREAD: &'static Bump = Box::leak(Box::new(Bump::new()));
}

type Invariant<'a> = PhantomData<fn(&'a ()) -> &'a ()>;
type NotSend = PhantomData<*const ()>;

/// Allocation context: the allocator and the brand. One register where it is passed; nothing on a dereference.
#[derive(Clone, Copy)]
pub struct Cx<'a> {
    bump: &'a Bump,
    _brand: Invariant<'a>,
    _thread: NotSend,
}

impl Cx<'static> {
    /// The thread's own arena, never freed (immortal storage).
    #[inline]
    pub fn leaked() -> Cx<'static> {
        Cx { bump: THREAD.with(|b| *b), _brand: PhantomData, _thread: PhantomData }
    }
}

impl<'a> Cx<'a> {
    #[inline(always)]
    pub fn alloc<T: 'a>(self, v: T) -> Ptr<'a, T> {
        Ptr(self.bump.alloc(v), PhantomData)
    }
    #[inline(always)]
    pub fn slice<T: Copy + 'a>(self, items: &[T]) -> PSlice<'a, T> {
        PSlice(self.bump.alloc_slice(items), items.len() as u32, PhantomData)
    }
    /// A fresh slice of cells holding `items`, for lists refilled in place (no plain view of the same bytes exists).
    #[inline(always)]
    pub fn cells<T: Copy + 'a>(self, items: &[T]) -> PSlice<'a, std::cell::Cell<T>> {
        PSlice(self.bump.alloc_slice(items), items.len() as u32, PhantomData)
    }
}

/// Write permission for shared objects of brand `'a`: invariant, `!Send`.
#[derive(Clone, Copy)]
pub struct Build<'a>(Invariant<'a>, NotSend);

impl Build<'static> {
    /// For immortal objects: storing a `'static` handle into a `'static` object is always sound.
    pub fn leaked() -> Build<'static> {
        Build(PhantomData, PhantomData)
    }
}

/// A freeable region with a fresh brand.
pub struct Region;

impl Region {
    pub fn scope<R>(f: impl for<'r> FnOnce(Cx<'r>) -> R) -> R {
        let bump = Bump::new();
        f(Cx { bump: &bump, _brand: PhantomData, _thread: PhantomData })
    }
}

/// A file version's storage, freed when the owner drops. See the module comment.
///
/// # Safety (for implementors of `Rebrand`)
/// `Of<'a>` must expose no way to store a value of brand `'a` into itself except through `Build<'a>`
/// (`AtomicP::set`), and must be covariant in `'a`.
pub unsafe trait Rebrand: 'static {
    type Of<'a>: 'a;
}

pub struct FileRegion<F: Rebrand> {
    _bump: Box<Bump>,
    root: NonZeroU32,
    _f: PhantomData<fn() -> F>,
}

impl<F: Rebrand> FileRegion<F> {
    pub fn build(f: impl for<'f> FnOnce(Cx<'f>, Build<'f>) -> Ptr<'f, F::Of<'f>>) -> FileRegion<F> {
        let bump = Box::new(Bump::new());
        let root = f(Cx { bump: &bump, _brand: PhantomData, _thread: PhantomData }, Build(PhantomData, PhantomData)).0;
        FileRegion { _bump: bump, root, _f: PhantomData }
    }
    /// The root, branded by the borrow of the owner (I1, I2: the memory lives while `'p` does).
    #[inline]
    pub fn view<'p>(&'p self) -> Ptr<'p, F::Of<'p>> {
        Ptr(self.root, PhantomData)
    }
}

/// Handle of an arena value of brand `'a`.
#[repr(transparent)]
pub struct Ptr<'a, T: 'a>(NonZeroU32, PhantomData<&'a T>);

impl<T> Clone for Ptr<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Ptr<'_, T> {}
impl<T> PartialEq for Ptr<'_, T> {
    fn eq(&self, o: &Self) -> bool {
        self.0 == o.0
    }
}
impl<T> Eq for Ptr<'_, T> {}
impl<T> std::hash::Hash for Ptr<'_, T> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.0.hash(h);
    }
}

impl<'a, T: 'a> Ptr<'a, T> {
    #[inline(always)]
    pub fn get(self) -> &'a T {
        // SAFETY: I1 and I2: a handle of brand `'a` names a live, initialized `T` at this offset for as long as `'a`.
        unsafe { &*base().add((self.0.get() as usize) << UNIT_SHIFT).cast::<T>() }
    }
    #[inline(always)]
    pub fn key(self) -> u32 {
        self.0.get()
    }
}

impl<'a, T: 'a> std::ops::Deref for Ptr<'a, T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        self.get()
    }
}

#[repr(C)]
pub struct Headed<H, T> {
    pub head: H,
    pub data: T,
}
#[repr(C)]
pub struct WithRare<T, R> {
    pub data: T,
    pub rare: R,
}

impl<'a, H: 'a, T: 'a> Ptr<'a, Headed<H, T>> {
    #[inline(always)]
    pub fn head(self) -> Ptr<'a, H> {
        Ptr(self.0, PhantomData)
    }
}

/// # Safety
/// As arm C's `Family`: `tag`/`rare` return the values stored at construction; a header with tag `T::TAG` heads a
/// `Headed<Self, T>` (or, with `rare`, a `Headed<Self, WithRare<T, T::Tail>>`); tags are distinct per family.
pub unsafe trait Family: Sized {
    fn tag(&self) -> u8;
    fn rare(&self) -> bool;
}
pub trait Payload<H: Family>: Sized {
    const TAG: u8;
}
pub trait Rare<H: Family>: Payload<H> {
    type Tail;
}

impl<'a, H: Family + 'a> Ptr<'a, H> {
    #[inline(always)]
    pub fn payload<T: Payload<H> + 'a>(self) -> Option<&'a T> {
        if self.tag() == T::TAG {
            // SAFETY: tag `T::TAG`: the head of a `Headed<H, T>` (`Family`), live for `'a` (I1, I2).
            Some(unsafe { &(*base().add((self.0.get() as usize) << UNIT_SHIFT).cast::<Headed<H, T>>()).data })
        } else {
            None
        }
    }
    #[inline(always)]
    pub fn rare_tail<T: Rare<H> + 'a>(self) -> Option<&'a T::Tail>
    where
        T::Tail: 'a,
    {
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

pub struct PSlice<'a, T: 'a>(NonZeroU32, u32, PhantomData<&'a [T]>);
impl<T> Clone for PSlice<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for PSlice<'_, T> {}
impl<'a, T: 'a> PSlice<'a, T> {
    #[inline(always)]
    pub fn get(self) -> &'a [T] {
        // SAFETY: made only by `Cx::slice`/`cells` for `self.1` initialized values at this offset, live as `Ptr::get`.
        unsafe { std::slice::from_raw_parts(base().add((self.0.get() as usize) << UNIT_SHIFT).cast::<T>(), self.1 as usize) }
    }
    #[inline(always)]
    pub fn len(self) -> usize {
        self.1 as usize
    }
}

/// An optional handle in an atomic, for objects shared between threads. Writes need the object's `Build<'a>`.
pub struct AtomicP<'a, T: 'a>(AtomicU32, PhantomData<&'a T>);

impl<'a, T: 'a> AtomicP<'a, T> {
    pub const fn new(v: Option<Ptr<'a, T>>) -> AtomicP<'a, T> {
        AtomicP(AtomicU32::new(match v {
            Some(p) => p.0.get(),
            None => 0,
        }), PhantomData)
    }
    #[inline(always)]
    pub fn get(&self) -> Option<Ptr<'a, T>> {
        NonZeroU32::new(self.0.load(Ordering::Relaxed)).map(|h| Ptr(h, PhantomData))
    }
    #[inline(always)]
    pub fn set(&self, _: Build<'a>, v: Option<Ptr<'a, T>>) {
        self.0.store(v.map_or(0, |p| p.0.get()), Ordering::Relaxed);
    }
}

/// A shared `u32` field: free reads, writes with the object's `Build<'a>`.
pub struct AtomicField<'a>(AtomicU32, PhantomData<&'a ()>);

impl<'a> AtomicField<'a> {
    pub const fn new(v: u32) -> AtomicField<'a> {
        AtomicField(AtomicU32::new(v), PhantomData)
    }
    #[inline(always)]
    pub fn get(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }
    #[inline(always)]
    pub fn set(&self, _: Build<'a>, v: u32) {
        self.0.store(v, Ordering::Relaxed);
    }
    #[inline(always)]
    pub fn or(&self, _: Build<'a>, v: u32) {
        self.0.fetch_or(v, Ordering::Relaxed);
    }
}
