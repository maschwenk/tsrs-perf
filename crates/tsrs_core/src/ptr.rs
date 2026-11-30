//! Go-style heap pointers for the port.
//!
//! The Go compiler is a graph of long-lived, mutually referencing, identity-compared
//! heap objects (nodes, symbols, types, links). We model that with a leak arena:
//! `P<T>` is a `Copy` pointer to a value that lives for the rest of the process.
//! Equality, hashing and ordering are by identity, like Go pointers. With compressed pointers (the default on
//! unix, `cfg(compressed_ptrs)`) a `P<T>` is a 32-bit handle: the value's offset in 8-byte units from the one
//! reserved range every arena allocates from (`reserve`). Handles are position independent: nothing that stores a
//! `P` (or its `to_bits` / `key`) stores an address.
//!
//! Mutable fields inside arena values use `Cell` / `RefCell`, or `OwnedCell` / `FrozenCell` in
//! objects shared between checker threads.
//!
//! Threading contract ("Threading" in docs/PORTING.md): values are only mutated by the thread that
//! created them (parser/binder per file, checker per checker). After a file is bound its AST and
//! symbols are read-only and shared. `P<T>` is therefore declared `Send + Sync`.

use crate::arena::{self, Arena, Checkpoint};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Deref;

thread_local! {
    /// The thread's own arena, set on first use (`own_arena`) and cleared by `release_own_arena`.
    static ARENA: std::cell::Cell<Option<&'static Arena>> = const { std::cell::Cell::new(None) };
    /// Hands the thread's own arena on when the thread exits (`own_arena` registers it).
    static RELEASE_AT_EXIT: ReleaseAtExit = const { ReleaseAtExit };
}

/// `release_own_arena` when the thread exits: a thread that ended without it kept its arena, which no thread
/// allocated in again. A watch session starts threads for each cycle (the signature job, the threads of the pools
/// that end with their program): on vscode, a thread arena (1 MiB) more about every 15 edits.
struct ReleaseAtExit;

impl Drop for ReleaseAtExit {
    fn drop(&mut self) {
        // The other thread locals may be gone: a scope cannot be open any more (its guard lived on the stack).
        if arena::no_scope_open_at_exit()
            && let Some(a) = ARENA.with(std::cell::Cell::take)
        {
            arena::give_spare_arena(a);
        }
    }
}

fn new_thread_arena() -> &'static Arena {
    let arena: &'static Arena = Box::leak(Box::new(Arena::new()));
    #[cfg(any(debug_assertions, feature = "checked-cells"))]
    shared_check::register(arena);
    crate::memsplit::register_arena(arena);
    arena
}

/// The current thread's own arena (never freed): on first use, an arena that a thread done allocating gave back
/// (`release_own_arena`), else a new one.
pub(crate) fn own_arena() -> &'static Arena {
    ARENA.with(|c| {
        if let Some(a) = c.get() {
            a
        } else {
            let a = arena::take_spare_arena().unwrap_or_else(new_thread_arena);
            c.set(Some(a));
            // Fails only while the thread exits (a destructor that allocates after the arena was handed on): that
            // arena stays with the thread.
            let _ = RELEASE_AT_EXIT.try_with(|_| ());
            a
        }
    })
}

/// Hands the calling thread's own arena to the next thread that needs one, for a thread that is done
/// allocating (a checker thread at the end of its task, a parse worker once the program is loaded).
///
/// That thread continues in the arena's current chunk, whose unused end is resident when the chunk has
/// transparent huge pages (the partly used 2 MiB block under the finger), instead of starting a chunk of its
/// own (notes/mem-linux-residency-32.md). The arena's objects stay where they are; the next owner only
/// allocates below the finger and reuses its free lists, whose blocks are dead. An allocation on this thread
/// afterwards takes another arena. Does nothing while a region, thread-arena or scratch scope is open (the
/// scope stack names the arena).
pub fn release_own_arena() {
    let Some(a) = ARENA.with(std::cell::Cell::get) else {
        return;
    };
    if !arena::no_scope_open() {
        return;
    }
    ARENA.with(|c| c.set(None));
    arena::give_spare_arena(a);
}

#[cold]
#[inline(never)]
fn init_current() -> &'static Arena {
    let a = own_arena();
    arena::CURRENT.with(|c| c.set(a));
    a
}

/// The current allocation target: a region entered on this thread (`arena::Region::enter`), else the thread's own
/// arena. A region is not `'static`, but it outlives every allocation made while it is entered by contract (see
/// `arena`), like the thread arena outlives everything.
#[inline]
fn with_arena<R>(f: impl FnOnce(&'static Arena) -> R) -> R {
    let p = arena::CURRENT.with(std::cell::Cell::get);
    let a = if p.is_null() {
        init_current()
    } else {
        // SAFETY: non-null `CURRENT` is the thread arena or a region kept alive by the entered scope.
        unsafe { &*p }
    };
    f(a)
}

/// The thread's scratch region (`arena::Region::enter_scratch`) if one is entered, else the current target
/// (`with_arena`).
#[inline]
fn with_scratch_arena<R>(f: impl FnOnce(&'static Arena) -> R) -> R {
    let s = arena::scratch_arena();
    if s.is_null() {
        return with_arena(f);
    }
    // SAFETY: the scratch region is kept alive (and locked by this thread) by its entered `ScratchScope`.
    f(unsafe { &*s })
}

/// The layout `P::new` allocates for a `T`. Compressed handles count 8-byte units, so every `P` target is 8-aligned
/// and padded to 8 (the padding keeps free-list classes, which assume 8-aligned blocks of `size` bytes, exact).
#[inline]
const fn p_layout<T>() -> std::alloc::Layout {
    let l = std::alloc::Layout::new::<T>();
    if cfg!(compressed_ptrs) {
        match l.align_to(8) {
            Ok(l) => l.pad_to_align(),
            Err(_) => panic!("layout"),
        }
    } else {
        l
    }
}

/// The arena value `offset` bytes from `r`, in the same arena allocation: a node's or a type's data struct
/// after its header, the header before it, or (offset 0) the struct whose first field `r` is.
///
/// A reference's provenance covers only its referent (`&Node` the 24-byte header), so a pointer stepped from
/// it to a neighbour is out of bounds under Stacked Borrows; the address is rebuilt with the provenance the
/// arena exposed for the whole chunk (`Arena::new_chunk_at`).
///
/// # Safety
/// `r` must be an arena value, and a `U` must live at `offset` bytes from it in the same allocation for `'a` (the
/// rest of the process for `'static`).
#[inline]
pub unsafe fn arena_neighbor<'a, T: ?Sized, U>(r: &T, offset: isize) -> &'a U {
    // SAFETY: the address is in an arena chunk, whose provenance was exposed, and holds a live `U` (this function's
    // contract).
    unsafe {
        &*std::ptr::with_exposed_provenance::<U>(
            std::ptr::from_ref(r).addr().wrapping_add_signed(offset),
        )
    }
}

/// Pointer to an arena value. Never null; use `Option<P<T>>` for Go's nil-able pointers
/// (it is pointer-sized).
///
/// A raw pointer, not a `&'static T`: a function argument that is a reference is protected for the whole call, so a
/// callee that gives its `P` argument back to the arena (`Binder::recycle_flow_label`) would write to memory a live
/// reference covers, which is undefined behaviour (Miri, Tree Borrows). `get` and `Deref` make the reference.
#[cfg(not(compressed_ptrs))]
#[repr(transparent)]
pub struct Ptr<'a, T: ?Sized + 'a>(std::ptr::NonNull<T>, std::marker::PhantomData<&'a T>);

/// Handle of an arena value: its offset from `reserve::base()` in 8-byte units (notes/mem-pointer-compression.md).
/// Never 0; `Option<P<T>>` is 4 bytes too.
#[cfg(compressed_ptrs)]
#[repr(transparent)]
pub struct Ptr<'a, T: ?Sized + 'a>(std::num::NonZeroU32, std::marker::PhantomData<&'a T>);

/// A handle whose target lives for the rest of the process.
///
/// That is true of the thread arenas, which are never freed, and is still assumed of every region until regions are
/// branded (notes/safety-core-port.md). `Ptr<'a, T>` with a shorter `'a` is a handle into storage freed when `'a`
/// ends; the lifetime is erased at run time, so both are the same 32-bit handle.
pub type P<T> = Ptr<'static, T>;

impl<T> P<T> {
    /// Allocates `value` in the current thread's leak arena. Destructors never run.
    #[inline]
    pub fn new(value: T) -> P<T> {
        Ptr::new_current(value)
    }
}

/// Handles rebuilt from their bits or key: for any lifetime, under the same contract (the bits came from a live handle
/// of that lifetime).
impl<'a, T> Ptr<'a, T> {
    /// The arena object at `bits`, which `to_bits` returned (tag bits cleared).
    ///
    /// # Safety
    /// `bits` must come from `to_bits` of a live `P<T>` (same `T`, or a type whose value starts there).
    #[inline]
    #[cfg_attr(
        compressed_ptrs,
        expect(
            clippy::verbose_bit_mask,
            reason = "the mask directly documents the encoded pointer's 8-byte alignment invariant"
        )
    )]
    pub unsafe fn from_bits(bits: usize) -> Ptr<'a, T> {
        #[cfg(compressed_ptrs)]
        {
            debug_assert!(bits != 0 && bits & 7 == 0);
            // SAFETY: `bits` came from `to_bits` of a live `P<T>` (this function's contract), whose handle is not 0.
            Ptr(
                unsafe {
                    std::num::NonZeroU32::new_unchecked((bits >> crate::reserve::UNIT_SHIFT) as u32)
                },
                std::marker::PhantomData,
            )
        }
        #[cfg(not(compressed_ptrs))]
        // SAFETY: `bits` is the exposed address of a live arena object (this function's contract).
        Ptr(
            unsafe {
                std::ptr::NonNull::new_unchecked(std::ptr::with_exposed_provenance_mut::<T>(bits))
            },
            std::marker::PhantomData,
        )
    }

    /// The object whose `key` is `key`.
    ///
    /// # Safety
    /// `key` must come from `key` of a live `P<T>` (same `T`, or a type whose value starts there).
    #[inline]
    pub unsafe fn from_key(key: PKey) -> Ptr<'a, T> {
        #[cfg(compressed_ptrs)]
        // SAFETY: `key` came from `key` of a live `P<T>` (this function's contract): its handle, not 0.
        return Ptr(unsafe { std::num::NonZeroU32::new_unchecked(key) }, std::marker::PhantomData);
        #[cfg(not(compressed_ptrs))]
        // SAFETY: `key` is the exposed address of a live arena object (this function's contract).
        return Ptr(
            unsafe {
                std::ptr::NonNull::new_unchecked(std::ptr::with_exposed_provenance_mut::<T>(key))
            },
            std::marker::PhantomData,
        );
    }

    /// `from_key` for an optional pointer: 0 is `None`.
    ///
    /// # Safety
    /// As `from_key`.
    #[inline]
    pub unsafe fn from_key_opt(key: PKey) -> Option<Ptr<'a, T>> {
        // SAFETY: a nonzero `key` came from `key` of a live `P<T>` (this function's contract).
        (key != 0).then(|| unsafe { Ptr::from_key(key) })
    }

    /// `from_bits` for an optional pointer: 0 is `None`.
    ///
    /// # Safety
    /// As `from_bits`.
    #[inline]
    pub unsafe fn from_bits_opt(bits: usize) -> Option<Ptr<'a, T>> {
        // SAFETY: nonzero `bits` came from `to_bits` of a live `P<T>` (this function's contract).
        (bits != 0).then(|| unsafe { Ptr::from_bits(bits) })
    }

    /// A pointer to an arena object (`Ptr::get` of a live `Ptr`, an object made with `alloc`, or a view of one that
    /// starts 8-aligned inside it). In compressed mode this is checked: anything outside the arena range (a static,
    /// a heap object) or not 8-aligned panics.
    #[inline]
    #[cfg(compressed_ptrs)]
    #[track_caller]
    pub fn from_ref(r: &'a T) -> Ptr<'a, T> {
        let off = std::ptr::from_ref::<T>(r).addr().wrapping_sub(crate::reserve::base().addr());
        if off >= crate::reserve::reserve_len() || off & 7 != 0 || off == 0 {
            from_static_failed(std::any::type_name::<T>(), std::ptr::from_ref::<T>(r).addr());
        }
        Ptr(
            std::num::NonZeroU32::new((off >> crate::reserve::UNIT_SHIFT) as u32).unwrap(),
            std::marker::PhantomData,
        )
    }
}

impl<T> P<T> {
    /// Checked handle conversion from a `'static` arena reference.
    #[inline]
    #[cfg(compressed_ptrs)]
    #[track_caller]
    pub fn from_static(r: &'static T) -> P<T> {
        P::from_ref(r)
    }
}

#[cfg(compressed_ptrs)]
#[cold]
#[inline(never)]
#[track_caller]
fn from_static_failed(ty: &str, addr: usize) -> ! {
    panic!(
        "P::<{ty}>::from_static({addr:#x}): not an 8-aligned object in the arena range (compressed pointers)"
    )
}

#[cfg(not(compressed_ptrs))]
impl<'a, T: ?Sized> Ptr<'a, T> {
    #[inline]
    pub const fn from_ref(r: &'a T) -> Ptr<'a, T> {
        Ptr(std::ptr::NonNull::from_ref(r), std::marker::PhantomData)
    }

    #[inline]
    pub const fn from_static(r: &'static T) -> P<T> {
        P::from_ref(r)
    }

    /// The underlying reference, for the handle's lifetime (`'static` for `P`), not tied to the borrow of `self`.
    #[inline]
    pub fn get(self) -> &'a T {
        // SAFETY: a `P` points to a live arena value (or a static), never moved and valid for the rest of the process.
        unsafe { &*self.0.as_ptr() }
    }

    #[inline]
    pub fn addr(self) -> usize {
        self.0.as_ptr().cast::<()>() as usize
    }

    /// Position-independent bits for packed words: the address here, the offset from the arena base in compressed
    /// mode. 8-aligned when `T` is (always with compressed pointers, where `p_layout` pads every target to 8), and below
    /// 2^48 (user-space addresses are below 2^48 on every supported platform), so callers may keep tags in the low 3
    /// bits of 8-aligned types and in the high 16 bits.
    #[inline]
    pub fn to_bits(self) -> usize {
        self.0.as_ptr().cast::<()>().expose_provenance()
    }
}

/// The allocations that follow the thread's current target (`with_arena`): `P::new`'s, for any lifetime. Like
/// `P::new`, they rely on the target outliving `'a` (the thread's arena lives for the process; a region outlives what
/// is allocated while it is entered, by contract: see `arena`). A branded owner allocates through its `Cx` instead;
/// these are for the paths that cannot yet (scratch and recycled allocation).
impl<'a, T: 'a> Ptr<'a, T> {
    /// `P::new` for a handle of lifetime `'a`.
    #[inline]
    pub fn new_current(value: T) -> Ptr<'a, T> {
        with_arena(|a| {
            let a: &'a Arena = a;
            let r = a.alloc_with(p_layout::<T>(), value);
            a.track_drop(std::ptr::from_mut::<T>(r), 1);
            // SAFETY: a fresh block of the current arena, laid out by `p_layout`; the arena outlives `'a` (above).
            unsafe { Ptr::from_arena(r) }
        })
    }

    /// `P::new` in the thread's scratch region if one is entered (`arena::Region::enter_scratch`), even while escaped
    /// from it: for values known to die with the scratch region (a node builder call's state, emit's nodes).
    #[inline]
    pub fn new_scratch(value: T) -> Ptr<'a, T> {
        with_scratch_arena(|a| {
            let a: &'a Arena = a;
            let r = a.alloc_with(p_layout::<T>(), value);
            a.track_drop(std::ptr::from_mut::<T>(r), 1);
            // SAFETY: a fresh block of the arena, laid out by `p_layout`.
            unsafe { Ptr::from_arena(r) }
        })
    }

    /// `P::new` or `P::new_scratch`.
    #[inline]
    pub fn new_in(scratch: bool, value: T) -> Ptr<'a, T> {
        if scratch { Ptr::new_scratch(value) } else { Ptr::new_current(value) }
    }

    /// `P::new` that first takes a block of the right size from the current thread's free list (see `free`).
    #[inline]
    pub fn new_recycled(value: T) -> Ptr<'a, T> {
        let class = const { arena::free_class(p_layout::<T>().size(), p_layout::<T>().align()) };
        if class != 0
            && let Some((block, a)) = with_arena(|a| a.pop_free(class).map(|b| (b, a)))
        {
            let p = block.cast::<T>();
            // SAFETY: a dead block of exactly `p_layout::<T>().size()` bytes, 8-aligned (`free_class`).
            unsafe { p.as_ptr().write(value) };
            a.track_drop(p.as_ptr(), 1);
            // SAFETY: as above; the block is now owned by the new value.
            return unsafe { Ptr::from_arena(&*p.as_ptr()) };
        }
        Ptr::new_current(value)
    }
}

impl<'a, T> Ptr<'a, T> {
    /// The same object viewed as a `U` (a header at the start of a larger allocation, or the reverse).
    ///
    /// # Safety
    /// A `U` must live at this address.
    #[inline]
    pub unsafe fn cast<U: 'a>(self) -> Ptr<'a, U> {
        #[cfg(compressed_ptrs)]
        return Ptr(self.0, std::marker::PhantomData);
        #[cfg(not(compressed_ptrs))]
        Ptr(self.0.cast::<U>(), std::marker::PhantomData)
    }

    /// The `n`-th element after this one in an arena array of `T` (pointer `add`; not named `add`, which would shadow `add` methods of `T`). Compressed: handle arithmetic,
    /// no address round trip (`T`'s size must be a multiple of 8, like every `P` target's).
    ///
    /// # Safety
    /// `self` must be an element of an arena array with at least `n` more elements.
    #[inline]
    #[must_use]
    unsafe fn array_add(self, n: usize) -> Ptr<'a, T> {
        #[cfg(compressed_ptrs)]
        {
            const {
                assert!(
                    std::mem::size_of::<T>().is_multiple_of(8),
                    "P::array_add needs 8-byte multiples"
                );
            };
            let h = self.0.get()
                + (n * (std::mem::size_of::<T>() >> crate::reserve::UNIT_SHIFT)) as u32;
            // SAFETY: `h` is past a nonzero handle, inside the same array (this function's contract).
            Ptr(unsafe { std::num::NonZeroU32::new_unchecked(h) }, std::marker::PhantomData)
        }
        #[cfg(not(compressed_ptrs))]
        // SAFETY: the array has at least `n` more elements after `self` (this function's contract).
        Ptr(unsafe { self.0.add(n) }, std::marker::PhantomData)
    }

    /// `unpack` for an optional pointer (low bits 0 = `None`).
    ///
    /// # Safety
    /// As `unpack`, or the low `PACK_BITS` bits are 0.
    #[inline]
    pub unsafe fn unpack_opt(w: u64) -> Option<Ptr<'a, T>> {
        #[cfg(compressed_ptrs)]
        // SAFETY: nonzero low bits came from `pack` (this function's contract).
        return (w as u32 != 0).then(|| unsafe { Self::unpack(w) });
        #[cfg(not(compressed_ptrs))]
        // SAFETY: nonzero low bits came from `pack` (this function's contract).
        return (w & PACK_MASK != 0).then(|| unsafe { Self::unpack(w) });
    }

    /// The object packed in the low bits of `w` by `pack` (higher bits may hold anything).
    ///
    /// # Safety
    /// The low `PACK_BITS` bits of `w` must come from `pack` of a live `P<T>`.
    #[inline]
    pub unsafe fn unpack(w: u64) -> Ptr<'a, T> {
        #[cfg(compressed_ptrs)]
        // SAFETY: the low bits came from `pack` of a live `P<T>` (this function's contract): its handle, not 0.
        return Ptr(
            unsafe { std::num::NonZeroU32::new_unchecked(w as u32) },
            std::marker::PhantomData,
        );
        #[cfg(not(compressed_ptrs))]
        {
            // `pack` shifts the address right by 3 on 64-bit targets and keeps it whole on 32-bit ones.
            #[cfg(target_pointer_width = "64")]
            let addr = ((w & PACK_MASK) << 3) as usize;
            #[cfg(target_pointer_width = "32")]
            let addr = (w & PACK_MASK) as usize;
            // SAFETY: the low bits are the exposed address of a live arena object, packed by `pack` (this function's
            // contract), so it is not null.
            Ptr(
                unsafe {
                    std::ptr::NonNull::new_unchecked(std::ptr::with_exposed_provenance_mut::<T>(
                        addr,
                    ))
                },
                std::marker::PhantomData,
            )
        }
    }

    /// `from_static` without its compressed-mode check, for hot paths whose reference is known to come from the arena.
    ///
    /// # Safety
    /// `r` must be an 8-aligned object in the arena: a block allocated with `p_layout` (`P::new`, `alloc`), or a view
    /// of one that starts 8-aligned inside it.
    #[inline]
    #[cfg_attr(
        compressed_ptrs,
        expect(
            clippy::verbose_bit_mask,
            reason = "the mask directly documents the arena's 8-byte alignment invariant"
        )
    )]
    pub unsafe fn from_arena(r: &'a T) -> Ptr<'a, T> {
        #[cfg(compressed_ptrs)]
        {
            let off = std::ptr::from_ref::<T>(r).addr().wrapping_sub(crate::reserve::base().addr());
            debug_assert!(
                off < crate::reserve::reserve_len() && off & 7 == 0 && off != 0,
                "P::from_arena outside the arena"
            );
            // SAFETY: `r` is an arena object (this function's contract), and the reservation's first granule is never
            // handed out, so its handle is not 0.
            Ptr(
                unsafe {
                    std::num::NonZeroU32::new_unchecked((off >> crate::reserve::UNIT_SHIFT) as u32)
                },
                std::marker::PhantomData,
            )
        }
        #[cfg(not(compressed_ptrs))]
        Ptr(std::ptr::NonNull::from_ref(r), std::marker::PhantomData)
    }
}

#[cfg(compressed_ptrs)]
impl<'a, T: ?Sized> Ptr<'a, T> {
    /// The value, for the handle's lifetime (`'static` for `P`), not tied to the borrow of `self`.
    #[inline]
    pub fn get(self) -> &'a T
    where
        T: Sized,
    {
        // SAFETY: a handle is the offset of a live arena object from the base of the reservation it lives in.
        unsafe {
            &*crate::reserve::base()
                .add((self.0.get() as usize) << crate::reserve::UNIT_SHIFT)
                .cast::<T>()
        }
    }

    /// The object's address.
    #[inline]
    pub fn addr(self) -> usize {
        crate::reserve::base().addr() + ((self.0.get() as usize) << crate::reserve::UNIT_SHIFT)
    }

    /// See the pointer-mode `to_bits`: here the byte offset from the base.
    #[inline]
    pub fn to_bits(self) -> usize {
        (self.0.get() as usize) << crate::reserve::UNIT_SHIFT
    }
}

/// Bits of a word that `P::pack` uses (the rest belongs to the caller).
pub const PACK_BITS: u32 = 45;
#[cfg(not(compressed_ptrs))]
const PACK_MASK: u64 = (1 << PACK_BITS) - 1;

/// The narrowest integer that identifies a `P` (`P::key`): the handle in compressed mode, else the address.
#[cfg(compressed_ptrs)]
pub type PKey = u32;
#[cfg(not(compressed_ptrs))]
pub type PKey = usize;

#[inline]
pub fn key_to_usize(key: PKey) -> usize {
    #[cfg(compressed_ptrs)]
    {
        key as usize
    }
    #[cfg(not(compressed_ptrs))]
    {
        key
    }
}

impl<T: ?Sized> Ptr<'_, T> {
    /// Identity as an integer, for tables keyed by object (eq and hash agree with `P`'s) and for packed fields
    /// (`from_key` turns it back; never 0).
    #[inline]
    pub fn key(self) -> PKey {
        #[cfg(compressed_ptrs)]
        return self.0.get();
        #[cfg(not(compressed_ptrs))]
        return self.0.as_ptr().cast::<()>().expose_provenance();
    }

    /// The pointer in the low `PACK_BITS` (45) bits of a word whose higher bits belong to the caller: the handle with
    /// compressed pointers (bits 32..45 stay 0, so `unpack` reads the low 32 bits and needs no mask), else the
    /// address / 8. 0 for `None` (`pack_opt`).
    #[inline]
    pub fn pack(self) -> u64 {
        #[cfg(compressed_ptrs)]
        return self.0.get() as u64;
        #[cfg(all(not(compressed_ptrs), target_pointer_width = "64"))]
        {
            let a = self.0.as_ptr().cast::<()>().expose_provenance() as u64;
            #[expect(
                clippy::verbose_bit_mask,
                reason = "The mask documents the three alignment bits reserved by the packed pointer."
            )]
            {
                assert!(
                    a & 7 == 0 && a >> (PACK_BITS + 3) == 0,
                    "address {a:#x} does not pack in 45 bits"
                );
            }
            a >> 3
        }
        // 32-bit targets: objects may be only 4-aligned, and every address fits in `PACK_BITS` unshifted.
        #[cfg(target_pointer_width = "32")]
        return self.0.as_ptr().cast::<()>().expose_provenance() as u64;
    }

    #[inline]
    pub fn pack_opt(p: Option<Self>) -> u64 {
        p.map_or(0, Self::pack)
    }

    /// `key` of an optional pointer, 0 for `None`.
    #[inline]
    pub fn key_opt(p: Option<Self>) -> PKey {
        p.map_or(0, Self::key)
    }

    /// `to_bits` of an optional pointer, 0 for `None`.
    #[inline]
    pub fn to_bits_opt(p: Option<Self>) -> usize {
        p.map_or(0, Self::to_bits)
    }
}

impl<T: ?Sized> Clone for Ptr<'_, T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: ?Sized> Copy for Ptr<'_, T> {}

#[cfg(not(compressed_ptrs))]
impl<T: ?Sized> Deref for Ptr<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        self.get()
    }
}

#[cfg(compressed_ptrs)]
impl<T> Deref for Ptr<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        self.get()
    }
}

#[cfg(not(compressed_ptrs))]
impl<T: ?Sized> PartialEq for Ptr<'_, T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.addr() == other.addr()
    }
}
#[cfg(compressed_ptrs)]
impl<T: ?Sized> PartialEq for Ptr<'_, T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<T: ?Sized> Eq for Ptr<'_, T> {}

impl<T: ?Sized> Hash for Ptr<'_, T> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        #[cfg(not(compressed_ptrs))]
        state.write_usize(self.addr());
        #[cfg(compressed_ptrs)]
        state.write_u32(self.0.get());
    }
}

impl<T: ?Sized> PartialOrd for Ptr<'_, T> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl<T: ?Sized> Ord for Ptr<'_, T> {
    #[inline]
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        #[cfg(not(compressed_ptrs))]
        return self.addr().cmp(&other.addr());
        #[cfg(compressed_ptrs)]
        return self.0.cmp(&other.0);
    }
}

/// Prints the address (the handle in compressed mode) only: arena graphs are cyclic, so a structural Debug would
/// recurse forever.
impl<T: ?Sized> fmt::Debug for Ptr<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[cfg(not(compressed_ptrs))]
        return write!(f, "P({:#x})", self.addr());
        #[cfg(compressed_ptrs)]
        return write!(f, "P(#{:#x})", self.0.get());
    }
}

// SAFETY: by decree, under the threading contract in the module docs: an arena value is mutated only by the thread
// that created it, and a file's AST and symbols are read-only once it is bound.
unsafe impl<T: ?Sized> Send for Ptr<'_, T> {}
// SAFETY: as for `Send`.
unsafe impl<T: ?Sized> Sync for Ptr<'_, T> {}

/// An element of an arena array whose elements are handed out as `P<V>` (link-store pages): 8-aligned in compressed
/// mode, where `P` targets must be; the same as `V` otherwise.
#[cfg_attr(compressed_ptrs, repr(C, align(8)))]
#[cfg_attr(not(compressed_ptrs), repr(transparent))]
#[derive(Default)]
pub struct PSlot<V>(pub V);

/// An arena array of `N` slots whose values are handed out as `P<V>`.
///
/// `N` is a power of two; `get(i)` is the value at `i mod N`, in bounds by construction. It allocates its own array,
/// so the array is in the arena (the handle arithmetic of `get` needs that).
pub struct PChunkIn<'a, V: 'a, const N: usize>(Ptr<'a, PSlot<V>>);

/// `PChunkIn` for the thread arena or a region entered the old way (`'static` handles).
pub type PChunk<V, const N: usize> = PChunkIn<'static, V, N>;

impl<V, const N: usize> Clone for PChunkIn<'_, V, N> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<V, const N: usize> Copy for PChunkIn<'_, V, N> {}

impl<V: Default, const N: usize> PChunk<V, N> {
    /// `N` default values in a fresh arena array (the current allocation target).
    pub fn new_default() -> Self {
        PChunkIn::from_slots(alloc_vec(
            std::iter::repeat_with(PSlot::<V>::default).take(N).collect(),
        ))
    }
}

impl<'a, V: Default + 'a, const N: usize> PChunkIn<'a, V, N> {
    /// `N` default values in a fresh array of `cx`'s arena.
    pub fn new_default_in(cx: impl AllocCx<'a>) -> Self {
        PChunkIn::from_slots(
            cx.alloc_vec(std::iter::repeat_with(PSlot::<V>::default).take(N).collect()),
        )
    }
}

impl<'a, V: 'a, const N: usize> PChunkIn<'a, V, N> {
    const POWER_OF_TWO: () = assert!(N.is_power_of_two(), "PChunk length must be a power of two");

    /// The chunk of an array its two constructors just allocated in an arena (private: the arena origin is what
    /// `get`'s handle arithmetic relies on).
    fn from_slots(slots: &'a [PSlot<V>]) -> Self {
        let () = Self::POWER_OF_TWO;
        assert_eq!(slots.len(), N, "PChunk of the wrong length");
        // Compressed: the handle is an offset; `get` rebuilds addresses from the reservation's base.
        #[cfg(compressed_ptrs)]
        // SAFETY: `slots` was just allocated in an arena by `new_default` or `new_default_in` (nonempty: `N >= 1`),
        // and slots are 8-aligned in compressed mode (`PSlot`'s alignment).
        let first = unsafe { Ptr::from_arena(&slots[0]) };
        // Plain pointers: derived from the whole slice, so `get` may reach every slot through it.
        #[cfg(not(compressed_ptrs))]
        let first =
            Ptr(std::ptr::NonNull::from(slots).cast::<PSlot<V>>(), std::marker::PhantomData);
        PChunkIn(first)
    }

    /// The value at `i mod N`.
    #[inline]
    pub fn get(self, i: usize) -> Ptr<'a, V> {
        // SAFETY: `i & (N - 1) < N`, and the array made by `from_slots` has `N` slots; `PSlot` is `repr(C)` /
        // `repr(transparent)` with the value first, so a `V` lives at each slot's address.
        unsafe { self.0.array_add(i & (N - 1)).cast::<V>() }
    }
}

/// A pointer to a `static` with `P`'s identity semantics (eq / hash / order by address): for Go package-level
/// `*T` variables such as the emit helpers, which a compressed `P` cannot point to.
#[repr(transparent)]
pub struct SP<T: 'static>(&'static T);

impl<T> SP<T> {
    #[inline]
    pub const fn from_static(r: &'static T) -> SP<T> {
        SP(r)
    }

    #[inline]
    fn addr(self) -> usize {
        std::ptr::from_ref::<T>(self.0) as usize
    }
}

impl<T> Clone for SP<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for SP<T> {}
impl<T> Deref for SP<T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        self.0
    }
}
impl<T> PartialEq for SP<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}
impl<T> Eq for SP<T> {}
impl<T> Hash for SP<T> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.addr());
    }
}
impl<T> fmt::Debug for SP<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SP({:#x})", self.addr())
    }
}
// `SP` is `Send` and `Sync` when `T` is `Sync` (auto traits of `&'static T`): every `SP` is made from a
// `static`, whose type is always `Sync`.

/// A `&'static str` in 8 bytes: the data pointer in the low 48 bits and the length in the high 16.
///
/// A string of `u16::MAX` bytes or more (or one whose address does not fit in 48 bits) is copied into the
/// arena after a `u32` length, and the length bits hold `u16::MAX`. `as_str` returns the same text (for short
/// strings, the same slice).
#[derive(Clone, Copy)]
#[cfg(target_pointer_width = "64")]
pub struct PackedStr(ExposedAddr);

/// A non-null address word (with the caller's tag bits) whose provenance was exposed when it was made. It is an
/// integer, so a type that stores one is `Send` and `Sync` exactly when its other fields are: `PackedStr` always (it
/// stands for a `&'static str`), `ThinSlice<T>` when `T: Sync` (its `PhantomData<&'static [T]>`). `as_ptr` takes
/// the exposed provenance back (the same machine code as a pointer field).
#[derive(Clone, Copy, PartialEq, Eq)]
struct ExposedAddr(std::num::NonZeroUsize);

impl ExposedAddr {
    #[inline]
    fn new<U>(p: std::ptr::NonNull<U>) -> ExposedAddr {
        ExposedAddr(p.expose_provenance())
    }
    #[inline]
    fn addr(self) -> std::num::NonZeroUsize {
        self.0
    }
    #[inline]
    fn as_ptr<U>(self) -> *mut U {
        std::ptr::with_exposed_provenance_mut(self.0.get())
    }
}

/// 32-bit targets (wasm32): a fat `&'static str` is already 8 bytes, so `PackedStr` is the reference itself.
#[derive(Clone, Copy)]
#[cfg(target_pointer_width = "32")]
pub struct PackedStr(&'static str);

#[cfg(target_pointer_width = "32")]
impl PackedStr {
    #[inline]
    pub fn new(s: &'static str) -> PackedStr {
        PackedStr(s)
    }

    #[inline]
    pub fn as_str(self) -> &'static str {
        self.0
    }
}

#[cfg(target_pointer_width = "64")]
const PACKED_STR_LEN_SHIFT: u32 = 48;
#[cfg(target_pointer_width = "64")]
const PACKED_STR_LONG: usize = u16::MAX as usize;

#[cfg(target_pointer_width = "64")]
impl PackedStr {
    #[inline]
    pub fn new(s: &'static str) -> PackedStr {
        let p = std::ptr::NonNull::from(s).cast::<u8>();
        if s.len() < PACKED_STR_LONG && p.addr().get() >> PACKED_STR_LEN_SHIFT == 0 {
            return PackedStr(ExposedAddr::new(
                p.map_addr(|a| a | (s.len() << PACKED_STR_LEN_SHIFT)),
            ));
        }
        PackedStr::new_long(s)
    }

    #[cold]
    fn new_long(s: &str) -> PackedStr {
        let len = u32::try_from(s.len()).expect("string longer than u32::MAX");
        // The length prefix (read back with `read_unaligned` in native order) and the bytes, 4-aligned in the arena.
        let mut bytes = Vec::with_capacity(4 + s.len());
        bytes.extend_from_slice(&len.to_ne_bytes());
        bytes.extend_from_slice(s.as_bytes());
        let p = std::ptr::NonNull::from(alloc_slice_aligned4(&bytes)).cast::<u8>();
        assert!(p.addr().get() >> PACKED_STR_LEN_SHIFT == 0, "arena address above 2^48");
        PackedStr(ExposedAddr::new(p.map_addr(|a| a | (PACKED_STR_LONG << PACKED_STR_LEN_SHIFT))))
    }

    #[inline]
    #[expect(
        clippy::disallowed_methods,
        reason = "from_utf8 here: +5% instructions, one checker (notes/lint-paydown-compiler.md)"
    )]
    pub fn as_str(self) -> &'static str {
        let len = self.0.addr().get() >> PACKED_STR_LEN_SHIFT;
        let p = self.0.as_ptr::<u8>().map_addr(|a| a & ((1 << PACKED_STR_LEN_SHIFT) - 1));
        // SAFETY: built by `new` from a `&'static str` of this length, or by `new_long` (length prefix + bytes).
        unsafe {
            let (p, len) = if len == PACKED_STR_LONG {
                (p.add(4).cast_const(), p.cast::<u32>().read_unaligned() as usize)
            } else {
                (p.cast_const(), len)
            };
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(p, len))
        }
    }
}

impl fmt::Debug for PackedStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_str().fmt(f)
    }
}

/// A `&'a [T]` in one word: the data pointer in the low 48 bits and the length in the high 16 (like
/// `PackedStr`).
///
/// A slice of 2^16 elements or more (or one whose address does not fit in 48 bits) is kept as a pointer to an
/// arena copy of the `&'a [T]` reference itself, tagged with bit 0 (`T` is at least 2-aligned, so a data
/// pointer never has it), so `get` returns exactly the slice that was packed (same pointer and length) in
/// either form. The word is never zero (a slice's data pointer, even an empty one's, is non-null), so
/// `Option<ThinSliceIn<'a, T>>` is one word too.
#[cfg(target_pointer_width = "64")]
pub struct ThinSliceIn<'a, T: 'a>(ExposedAddr, std::marker::PhantomData<&'a [T]>);

/// 32-bit targets (wasm32): the data pointer and the length, 8 bytes like a fat `&'a [T]` (and `Option` of it
/// uses the non-null niche).
///
/// Every slice fits, so the only long form is `from_ref`'s: the address of the `&'a [T]`
/// it reads, tagged with bit 0 (`T` is at least 2-aligned, so a data pointer never has it).
#[cfg(target_pointer_width = "32")]
pub struct ThinSliceIn<'a, T: 'a>(ExposedAddr, usize, std::marker::PhantomData<&'a [T]>);

#[cfg(target_pointer_width = "32")]
impl<'a, T> ThinSliceIn<'a, T> {
    const ALIGNED: () =
        assert!(std::mem::align_of::<T>() >= 2, "ThinSlice needs bit 0 of the data pointer");

    #[inline]
    pub fn new(s: &'a [T]) -> Self {
        let () = Self::ALIGNED;
        ThinSliceIn(
            ExposedAddr::new(std::ptr::NonNull::from(s).cast::<()>()),
            s.len(),
            std::marker::PhantomData,
        )
    }

    /// `new` (every slice fits on 32-bit targets; the context is for the same API as 64-bit targets).
    #[inline]
    pub fn new_in(_cx: impl AllocCx<'a>, s: &'a [T]) -> Self {
        Self::new(s)
    }

    /// A long-form slice that reads `*r` (as on 64-bit targets).
    pub fn from_ref(r: &'a &'a [T]) -> Self {
        let () = Self::ALIGNED;
        ThinSliceIn(
            ExposedAddr::new(
                std::ptr::NonNull::from(r).cast::<()>().map_addr(|a| a | THIN_LONG_TAG),
            ),
            0,
            std::marker::PhantomData,
        )
    }

    /// Whether this is the long form (`from_ref`).
    #[inline]
    pub fn is_long(self) -> bool {
        self.0.addr().get() & THIN_LONG_TAG != 0
    }

    /// The `&'a [T]` a long-form slice reads (`None` for the short form).
    #[inline]
    pub fn long_ref(self) -> Option<&'a &'a [T]> {
        let r = self.0.as_ptr::<&'a [T]>().map_addr(|a| a & !THIN_LONG_TAG).cast_const();
        // SAFETY: a long form was built by `from_ref` from a `&'a &'a [T]`.
        self.is_long().then(|| unsafe { &*r })
    }

    #[inline]
    pub fn get(self) -> &'a [T] {
        if let Some(r) = self.long_ref() {
            return r;
        }
        let p = self.0.as_ptr::<T>().cast_const();
        // SAFETY: built by `new` from a `&'a [T]` of this length.
        unsafe { std::slice::from_raw_parts(p, self.1) }
    }
}

#[cfg(target_pointer_width = "64")]
const THIN_LEN_SHIFT: u32 = 48;
#[cfg(target_pointer_width = "64")]
const THIN_ADDR_MASK: usize = (1 << THIN_LEN_SHIFT) - 1;
const THIN_LONG_TAG: usize = 1;

impl<T> Clone for ThinSliceIn<'_, T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for ThinSliceIn<'_, T> {}

/// Identity: the same pointer and length (the shared-graph overlay's "unset" test).
impl<T> PartialEq for ThinSliceIn<'_, T> {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(target_pointer_width = "64")]
        return self.0 == other.0;
        #[cfg(target_pointer_width = "32")]
        return self.0 == other.0 && self.1 == other.1;
    }
}

impl<T> Default for ThinSliceIn<'_, T> {
    fn default() -> Self {
        #[cfg(target_pointer_width = "64")]
        return ThinSliceIn::short(&[]).expect("an empty slice has the short form");
        #[cfg(target_pointer_width = "32")]
        return ThinSliceIn::new(&[]);
    }
}

#[cfg(target_pointer_width = "64")]
impl<'a, T> ThinSliceIn<'a, T> {
    const ALIGNED: () =
        assert!(std::mem::align_of::<T>() >= 2, "ThinSlice needs bit 0 of the data pointer");

    /// The short form of `s`, when its address and length fit (`None` for 2^16 elements or more).
    #[inline]
    fn short(s: &'a [T]) -> Option<Self> {
        let () = Self::ALIGNED;
        let p = std::ptr::NonNull::from(s).cast::<()>();
        if (p.addr().get() >> THIN_LEN_SHIFT) | (s.len() >> (usize::BITS - THIN_LEN_SHIFT)) == 0 {
            return Some(ThinSliceIn(
                ExposedAddr::new(p.map_addr(|a| a | (s.len() << THIN_LEN_SHIFT))),
                std::marker::PhantomData,
            ));
        }
        None
    }

    /// `new`, keeping a long slice's record in `cx`'s arena.
    #[inline]
    pub fn new_in(cx: impl AllocCx<'a>, s: &'a [T]) -> Self {
        if let Some(t) = Self::short(s) {
            return t;
        }
        Self::new_long_in(cx, s)
    }

    #[cold]
    fn new_long_in(cx: impl AllocCx<'a>, s: &'a [T]) -> Self {
        Self::from_ref(cx.alloc(s).get())
    }

    /// A long-form slice that reads `*r` (a `&'a [T]` at a stable address that the owner may give a special
    /// meaning, such as `tsrs_ast`'s lazily parsed node lists, which check `is_long` before `get`).
    pub fn from_ref(r: &'a &'a [T]) -> Self {
        let p = std::ptr::NonNull::from(r).cast::<()>();
        assert!(p.addr().get() >> THIN_LEN_SHIFT == 0, "arena address above 2^48");
        ThinSliceIn(ExposedAddr::new(p.map_addr(|a| a | THIN_LONG_TAG)), std::marker::PhantomData)
    }

    /// Whether this is the long form (`new_long`, `from_ref`).
    #[inline]
    pub fn is_long(self) -> bool {
        self.0.addr().get() & THIN_LONG_TAG != 0
    }

    /// The `&'a [T]` a long-form slice reads (`None` for the short form).
    #[inline]
    pub fn long_ref(self) -> Option<&'a &'a [T]> {
        let r = self.0.as_ptr::<&'a [T]>().map_addr(|a| a & !THIN_LONG_TAG).cast_const();
        // SAFETY: a long form was built by `new_long` or `from_ref` from a `&'a &'a [T]`.
        self.is_long().then(|| unsafe { &*r })
    }

    #[inline]
    pub fn get(self) -> &'a [T] {
        let w = self.0.addr().get();
        if w & THIN_LONG_TAG != 0 {
            return self.get_long();
        }
        let p = self.0.as_ptr::<()>().map_addr(|a| a & THIN_ADDR_MASK);
        // SAFETY: built by `new` from a `&'a [T]` of this length.
        unsafe { std::slice::from_raw_parts(p as *const T, w >> THIN_LEN_SHIFT) }
    }

    // Kept as a direct dereference: routing it through `long_ref` (one block fewer) added 0.5% single-threaded
    // instructions on webpack, typeorm and t3code-server, by changing how `get` inlines (notes/safety-core-port.md).
    #[cold]
    fn get_long(self) -> &'a [T] {
        let r = self.0.as_ptr::<&'a [T]>().map_addr(|a| a & !THIN_LONG_TAG).cast_const();
        // SAFETY: built by `new_long`: a tagged pointer to the `&'a [T]` itself.
        unsafe { *r }
    }
}

#[cfg(target_pointer_width = "64")]
impl<'a, T: 'a> ThinSliceIn<'a, T> {
    /// A long slice's record goes to the current target (`Ptr::new_current`: `P::new`'s arena, which outlives `'a`
    /// by `P::new`'s contract); `new_in` puts it in a context's arena instead.
    #[inline]
    pub fn new(s: &'a [T]) -> Self {
        if let Some(t) = Self::short(s) {
            return t;
        }
        Self::new_long(s)
    }

    #[cold]
    fn new_long(s: &'a [T]) -> Self {
        Self::from_ref(Ptr::new_current(s).get())
    }
}

// `ThinSliceIn<'a, T>` is `Send` and `Sync` when `T: Sync`, like the `&'a [T]` it stands for (auto traits).

impl<T: fmt::Debug> fmt::Debug for ThinSliceIn<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

/// A `Cell<&'a [T]>` in one word (a `ThinSlice`). `get` returns exactly the slice last `set` (same pointer and
/// length).
pub struct ThinSliceCellIn<'a, T: 'a>(std::cell::Cell<ThinSliceIn<'a, T>>);

impl<'a, T: 'a> ThinSliceCellIn<'a, T> {
    #[inline]
    pub fn new(s: &'a [T]) -> Self {
        ThinSliceCellIn(std::cell::Cell::new(ThinSliceIn::new(s)))
    }
    #[inline]
    pub fn set(&self, s: &'a [T]) {
        self.0.set(ThinSliceIn::new(s));
    }
}

impl<'a, T> ThinSliceCellIn<'a, T> {
    /// `new` for a slice of `cx`'s region.
    #[inline]
    pub fn new_in(cx: impl AllocCx<'a>, s: &'a [T]) -> Self {
        ThinSliceCellIn(std::cell::Cell::new(ThinSliceIn::new_in(cx, s)))
    }
    #[inline]
    pub fn get(&self) -> &'a [T] {
        self.0.get().get()
    }
    /// `set` for a slice of `cx`'s region.
    #[inline]
    pub fn set_in(&self, cx: impl AllocCx<'a>, s: &'a [T]) {
        self.0.set(ThinSliceIn::new_in(cx, s));
    }
}

impl<T> Default for ThinSliceCellIn<'_, T> {
    fn default() -> Self {
        ThinSliceCellIn(std::cell::Cell::new(ThinSliceIn::default()))
    }
}

/// A `Cell<Option<&'a [T]>>` in one word, like `ThinSliceCell` (for Go slices whose nil differs from empty).
pub struct OptionThinSliceCellIn<'a, T: 'a>(std::cell::Cell<Option<ThinSliceIn<'a, T>>>);

impl<'a, T: 'a> OptionThinSliceCellIn<'a, T> {
    #[inline]
    pub fn set(&self, s: Option<&'a [T]>) {
        self.0.set(s.map(ThinSliceIn::new));
    }
}

impl<'a, T> OptionThinSliceCellIn<'a, T> {
    #[inline]
    pub fn get(&self) -> Option<&'a [T]> {
        self.0.get().map(ThinSliceIn::get)
    }
    /// `set` for a slice of `cx`'s region.
    #[inline]
    pub fn set_in(&self, cx: impl AllocCx<'a>, s: Option<&'a [T]>) {
        self.0.set(s.map(|s| ThinSliceIn::new_in(cx, s)));
    }
}

impl<T> Default for OptionThinSliceCellIn<'_, T> {
    fn default() -> Self {
        OptionThinSliceCellIn(std::cell::Cell::new(None))
    }
}

const _: () = assert!(
    std::mem::size_of::<ThinSliceCell<u16>>() == 8
        && std::mem::size_of::<OptionThinSliceCell<u16>>() == 8
);

#[repr(C, packed(4))]
struct PackedSlice<T> {
    ptr: std::ptr::NonNull<T>,
    len: u32,
}

impl<T> Clone for PackedSlice<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for PackedSlice<T> {}

/// A `Cell<&'a [T]>` in 12 bytes with 4-byte alignment (data pointer + `u32` length), so a struct can
/// pack it with other 4-byte fields instead of padding a 16-byte slice reference.
///
/// `get` returns exactly the slice last `set` (same pointer and length).
pub struct SliceCellIn<'a, T: 'a>(
    std::cell::Cell<PackedSlice<T>>,
    std::marker::PhantomData<&'a [T]>,
);

impl<'a, T> SliceCellIn<'a, T> {
    #[inline]
    pub fn new(s: &'a [T]) -> Self {
        SliceCellIn(std::cell::Cell::new(Self::pack(s)), std::marker::PhantomData)
    }
    #[inline]
    fn pack(s: &'a [T]) -> PackedSlice<T> {
        PackedSlice {
            ptr: std::ptr::NonNull::from(s).cast(),
            len: u32::try_from(s.len()).expect("slice longer than u32::MAX"),
        }
    }
    #[inline]
    pub fn get(&self) -> &'a [T] {
        let p = self.0.get();
        // SAFETY: built from a `&'a [T]` of this length.
        unsafe { std::slice::from_raw_parts(p.ptr.as_ptr(), p.len as usize) }
    }
    #[inline]
    pub fn set(&self, s: &'a [T]) {
        self.0.set(Self::pack(s));
    }
}

impl<T> Default for SliceCellIn<'_, T> {
    fn default() -> Self {
        SliceCellIn::new(&[])
    }
}

#[repr(C, packed(4))]
struct PackedOptionSlice<T> {
    ptr: *const T, // null = None (a slice's data pointer, even an empty one's, is never null)
    len: u32,
}

impl<T> Clone for PackedOptionSlice<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for PackedOptionSlice<T> {}

/// A `Cell<Option<&'a [T]>>` in 12 bytes with 4-byte alignment, like `SliceCell` (for Go slices whose nil
/// differs from empty).
pub struct OptionSliceCellIn<'a, T: 'a>(
    std::cell::Cell<PackedOptionSlice<T>>,
    std::marker::PhantomData<&'a [T]>,
);

impl<'a, T> OptionSliceCellIn<'a, T> {
    #[inline]
    fn new(s: Option<&'a [T]>) -> Self {
        OptionSliceCellIn(std::cell::Cell::new(Self::pack(s)), std::marker::PhantomData)
    }
    #[inline]
    fn pack(s: Option<&'a [T]>) -> PackedOptionSlice<T> {
        match s {
            Some(s) => PackedOptionSlice {
                ptr: s.as_ptr(),
                len: u32::try_from(s.len()).expect("slice longer than u32::MAX"),
            },
            None => PackedOptionSlice { ptr: std::ptr::null(), len: 0 },
        }
    }
    #[inline]
    pub fn get(&self) -> Option<&'a [T]> {
        let p = self.0.get();
        // SAFETY: a non-null pointer was built from a `&'a [T]` of this length.
        (!p.ptr.is_null()).then(|| unsafe { std::slice::from_raw_parts(p.ptr, p.len as usize) })
    }
    #[inline]
    pub fn set(&self, s: Option<&'a [T]>) {
        self.0.set(Self::pack(s));
    }
}

impl<T> Default for OptionSliceCellIn<'_, T> {
    fn default() -> Self {
        OptionSliceCellIn::new(None)
    }
}

/// The `'static` slice containers under their usual names; the `In` forms take the slice's lifetime.
pub type ThinSlice<T> = ThinSliceIn<'static, T>;
pub type ThinSliceCell<T> = ThinSliceCellIn<'static, T>;
pub type OptionThinSliceCell<T> = OptionThinSliceCellIn<'static, T>;
pub type SliceCell<T> = SliceCellIn<'static, T>;
pub type OptionSliceCell<T> = OptionSliceCellIn<'static, T>;
#[cfg(not(compressed_ptrs))]
pub type PSliceCellIn<'a, T> = SliceCellIn<'a, T>;
#[cfg(compressed_ptrs)]
pub type PSliceCellIn<'a, T> = ThinSliceCellIn<'a, T>;

/// Chooses the slice-cell layout that fits the current pointer representation.
///
/// `Cell<&'static [T]>` for structs of handles: a 12-byte 4-aligned `SliceCell` packs with the 4-byte fields
/// around it next to 8-byte pointers, an 8-byte `ThinSliceCell` packs tighter next to 4-byte handles
/// (compressed pointers).
#[cfg(not(compressed_ptrs))]
pub type PSliceCell<T> = SliceCell<T>;
#[cfg(compressed_ptrs)]
pub type PSliceCell<T> = ThinSliceCell<T>;

/// Copies a slice into the arena. Use for Go slices that are stored in long-lived objects.
#[inline]
pub fn alloc_slice<'a, T: Copy + 'a>(items: &[T]) -> &'a [T] {
    if items.is_empty() {
        return &[];
    }
    // The current arena outlives `'a` (`Ptr::new_current`'s contract; `'static` for the thread arena).
    with_arena(|a| {
        let a: &'a Arena = a;
        &*a.alloc_slice_copy(items)
    })
}

/// `alloc_slice` in the thread's scratch region if one is entered (see `P::new_scratch`), else like `alloc_slice`.
#[inline]
pub fn alloc_slice_scratch<T: Copy>(items: &[T]) -> &'static [T] {
    if items.is_empty() {
        return &[];
    }
    let s: &'static [T] = with_scratch_arena(|a| &*a.alloc_slice_copy(items));
    s
}

/// `alloc_vec` in the thread's scratch region if one is entered (see `P::new_scratch`), else like `alloc_vec`.
#[inline]
pub fn alloc_vec_scratch<T>(items: Vec<T>) -> &'static [T] {
    if items.is_empty() {
        return &[];
    }
    let s: &'static [T] = with_scratch_arena(|a| {
        let s = a.alloc_vec(items);
        a.track_drop(s.as_mut_ptr(), s.len());
        &*s
    });
    s
}

/// `alloc_slice` of bytes, 4-aligned (for a length prefix read as `u32`).
#[inline]
pub(crate) fn alloc_slice_aligned4(items: &[u8]) -> &'static [u8] {
    let layout =
        std::alloc::Layout::from_size_align(items.len().max(1), 4).expect("arena slice layout");
    let p = with_arena(|a| a.alloc_layout(layout));
    // SAFETY: fresh memory for `items.len()` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(items.as_ptr(), p.as_ptr(), items.len());
        std::slice::from_raw_parts(p.as_ptr(), items.len())
    }
}

/// Moves a `Vec` of arbitrary (possibly non-`Copy`) items into the arena.
#[inline]
pub fn alloc_vec<'a, T: 'a>(items: Vec<T>) -> &'a [T] {
    if items.is_empty() {
        return &[];
    }
    // The current arena outlives `'a` (`Ptr::new_current`'s contract; `'static` for the thread arena).
    with_arena(|a| {
        let a: &'a Arena = a;
        let s = a.alloc_vec(items);
        a.track_drop(s.as_mut_ptr(), s.len());
        &*s
    })
}

/// `alloc_slice` that first takes a block of the right size from the current thread's free list (see `free`).
#[inline]
pub fn alloc_slice_recycled<'a, T: Copy + 'a>(items: &[T]) -> &'a [T] {
    if items.is_empty() {
        return &[];
    }
    let class = arena::free_class(std::mem::size_of_val(items), std::mem::align_of::<T>());
    if class != 0
        && let Some(block) = with_arena(|a| a.pop_free(class))
    {
        let p = block.cast::<T>();
        // SAFETY: a dead block of exactly `size_of_val(items)` bytes, 8-aligned; `T: Copy`. The current arena outlives
        // `'a` (as for `Ptr::new_current`).
        let s: &'a [T] = unsafe {
            std::ptr::copy_nonoverlapping(items.as_ptr(), p.as_ptr(), items.len());
            std::slice::from_raw_parts(p.as_ptr(), items.len())
        };
        return s;
    }
    with_arena(|a| {
        let a: &'a Arena = a;
        &*a.alloc_slice_copy(items)
    })
}

/// Gives a dead arena block back to the current thread's free list for its size (8-byte multiples up to
/// `arena::MAX_FREE_SIZE`, alignment <= 8; other sizes are ignored).
///
/// Use the `free!` / `free_slice!` macros, which pass the block as an address: a `P<T>` / `&T` argument would
/// be a live, protected reference to the memory while it is overwritten. Destructors do not run. The caller
/// has proved that nothing reachable or live points to the block: the next `new_recycled` /
/// `alloc_slice_recycled` of that size reuses it. With `TSRS_ARENA_POISON=1` the block is filled with
/// `arena::POISON` instead and never reused.
///
/// A function that frees a block must not have received it as a reference parameter (`&T`, `&[T]`): a
/// reference parameter is a protected borrow for the whole call (LLVM `noalias readonly`), so writing the
/// free-list link into the block is undefined behaviour, and LLVM may delete that write. It did, in
/// `recycle_mapper_with_targets`, once `panic = "abort"` made the calls around it `nounwind`: the block
/// stayed on the free list with its old contents as the link, and the next allocation of that size crashed
/// (notes/fix-arena-recycle-uaf.md). Pass the block as a `P<T>`, as an address, or as a raw slice
/// (`free_slice_ptr`).
///
/// # Safety
/// No live object, local or cache may point into the block afterwards, no function on the stack may hold it
/// as a reference parameter, and it must be an arena block of exactly `size` bytes.
#[inline]
pub unsafe fn free_raw(addr: usize, size: usize, align: usize, needs_drop: bool) {
    // SAFETY: nothing points into the block afterwards (this function's contract).
    with_arena(|a| unsafe { arena::free_block(a, addr, size, align, needs_drop) });
}

/// `free_slice!` for a slice passed as a raw pointer: the form a function takes when it frees a slice its
/// caller made (see `free_raw`: a `&[T]` parameter would be a protected borrow of the memory being freed).
///
/// Empty slices are ignored.
///
/// # Safety
/// As for `free_raw`: `s` is a whole arena slice that nothing uses afterwards.
#[inline]
pub unsafe fn free_slice_ptr<T>(s: *const [T]) {
    if s.len() != 0 {
        // SAFETY: the caller's contract (`free_raw`).
        unsafe {
            free_raw(
                s.cast::<T>() as usize,
                s.len() * std::mem::size_of::<T>(),
                std::mem::align_of::<T>(),
                std::mem::needs_drop::<T>(),
            );
        };
    }
}

#[doc(hidden)]
#[inline]
pub fn layout_of_pointee<T: ?Sized>(p: &T) -> (usize, usize, bool) {
    (std::mem::size_of_val(p), std::mem::align_of_val(p), std::mem::needs_drop::<T>())
}

#[doc(hidden)]
#[inline]
pub fn layout_of_p<T>(_: Ptr<'_, T>) -> (usize, usize, bool) {
    (p_layout::<T>().size(), p_layout::<T>().align(), std::mem::needs_drop::<T>())
}

/// `free!(p)`: gives the arena object `p: P<T>` back (`free_raw`). Unsafe: see `free_raw`.
#[macro_export]
macro_rules! free {
    ($p:expr_2021) => {{
        let p = $p;
        let (size, align, needs_drop) = $crate::ptr::layout_of_p(p);
        $crate::ptr::free_raw(p.addr(), size, align, needs_drop)
    }};
}

/// `free_slice!(s)`: gives the arena slice `s: &'static [T]` back (empty slices are ignored; it must not be a static
/// or a sub-slice). Unsafe: see `free_raw`.
#[macro_export]
macro_rules! free_slice {
    ($s:expr_2021) => {{
        let s = $s;
        if !s.is_empty() {
            let (size, align, needs_drop) = $crate::ptr::layout_of_pointee(s);
            $crate::ptr::free_raw(s.as_ptr() as usize, size, align, needs_drop)
        }
    }};
}

/// The current thread's arena position, for discarding a speculative parse (`arena_rewind`).
#[inline]
pub fn arena_checkpoint() -> Checkpoint {
    with_arena(super::arena::Arena::checkpoint)
}

/// Reclaims checkpoint allocations only when no reference can survive them.
///
/// Discards everything the current thread allocated in the arena since `cp`, if nothing can point to it: the
/// caller guarantees that its own data does not, and the arena skips the rewind when a chunk was added or a
/// free / `arena_pin` happened since `cp` (see `arena`).
///
/// Checkpoints nest: rewind in reverse order.
#[inline]
pub fn arena_rewind(cp: Checkpoint) {
    with_arena(|a| arena::rewind(a, cp));
}

/// Whether `arena_rewind(cp)` would discard what was allocated since `cp` (same chunk, no free or pin since).
#[inline]
pub fn arena_rewindable(cp: &Checkpoint) -> bool {
    with_arena(|a| a.rewindable_now(cp))
}

/// Prevents rewinding checkpoints whose allocations have escaped.
///
/// Declares that data allocated since the innermost open checkpoint may now be referenced from a structure
/// that outlives it (a cache, a list that is not rolled back), so no open checkpoint may be rewound.
#[inline]
pub fn arena_pin() {
    with_arena(super::arena::Arena::bump_epoch);
}

/// A UTF-8 string constructed directly in the current arena.
///
/// Growing allocates a larger arena block and leaves the previous block behind, as a bump allocator cannot
/// free it. Give the builder a realistic initial capacity when possible. Like every arena allocation API in
/// this module, a builder must not outlive or cross the allocation scope in which it was created.
pub struct ArenaStringBuilder {
    ptr: std::ptr::NonNull<u8>,
    len: usize,
    capacity: usize,
}

impl ArenaStringBuilder {
    /// Creates an empty builder without allocating.
    #[inline]
    fn new() -> ArenaStringBuilder {
        ArenaStringBuilder { ptr: std::ptr::NonNull::dangling(), len: 0, capacity: 0 }
    }

    /// Creates an empty builder with at least `capacity` bytes allocated in the current arena.
    #[inline]
    pub fn with_capacity(capacity: usize) -> ArenaStringBuilder {
        if capacity == 0 {
            return ArenaStringBuilder::new();
        }
        ArenaStringBuilder { ptr: arena_string_capacity(capacity), len: 0, capacity }
    }

    #[inline]
    fn reserve(&mut self, additional: usize) {
        let required = self.len.checked_add(additional).expect("arena string length overflow");
        if required > self.capacity {
            self.grow(required);
        }
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, required: usize) {
        let doubled = self.capacity.checked_mul(2).unwrap_or(required);
        let capacity = doubled.max(required).max(16);
        let ptr = arena_string_capacity(capacity);
        if self.len != 0 {
            // SAFETY: the old block contains `len` initialized bytes, and the new block has `capacity >= len` bytes.
            // Separate arena allocations do not overlap.
            unsafe { std::ptr::copy_nonoverlapping(self.ptr.as_ptr(), ptr.as_ptr(), self.len) };
        }
        self.ptr = ptr;
        self.capacity = capacity;
    }

    #[inline]
    pub fn push_str(&mut self, value: &str) {
        self.reserve(value.len());
        if !value.is_empty() {
            // SAFETY: reserve left at least `value.len()` bytes after `len`; the source is a valid separate `str`.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    value.as_ptr(),
                    self.ptr.as_ptr().add(self.len),
                    value.len(),
                );
            };
            self.len += value.len();
        }
    }

    #[inline]
    pub fn push(&mut self, value: char) {
        let mut bytes = [0; 4];
        self.push_str(value.encode_utf8(&mut bytes));
    }

    /// Finalizes the builder. The returned string lives as long as the arena allocation scope.
    #[inline]
    pub fn into_str(self) -> &'static str {
        if self.len == 0 {
            return "";
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "the builder preserves UTF-8 validity by construction"
        )]
        // SAFETY: the first `len` bytes were written only by `push_str` and `push`, so they are valid UTF-8. The
        // allocation is in the arena and follows this module's arena-lifetime contract.
        unsafe {
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(self.ptr.as_ptr(), self.len))
        }
    }
}

impl Default for ArenaStringBuilder {
    fn default() -> Self {
        ArenaStringBuilder::new()
    }
}

impl fmt::Write for ArenaStringBuilder {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        self.push_str(value);
        Ok(())
    }

    fn write_char(&mut self, value: char) -> fmt::Result {
        self.push(value);
        Ok(())
    }
}

#[inline]
fn arena_string_capacity(capacity: usize) -> std::ptr::NonNull<u8> {
    let layout =
        std::alloc::Layout::from_size_align(capacity, 1).expect("arena string capacity overflow");
    with_arena(|a| a.alloc_layout(layout))
}

/// Copies a string into the arena.
#[inline]
pub fn alloc_str<'a>(s: &str) -> &'a str {
    if s.is_empty() {
        return "";
    }
    // The current arena outlives `'a` (`Ptr::new_current`'s contract; `'static` for the thread arena).
    with_arena(|a| {
        let a: &'a Arena = a;
        &*a.alloc_str(s)
    })
}

/// `alloc_str` in the thread's scratch region if one is entered (see `P::new_scratch`), else like `alloc_str`.
#[inline]
pub fn alloc_str_scratch(s: &str) -> &'static str {
    if s.is_empty() {
        return "";
    }
    let r: &'static str = with_scratch_arena(|a| &*a.alloc_str(s));
    r
}

/// Allocates a plain `&'static T` (for values that do not need pointer identity semantics).
#[inline]
pub fn alloc<T>(value: T) -> &'static T {
    let r: &'static T = with_arena(|a| {
        let r = a.alloc_with(p_layout::<T>(), value);
        a.track_drop(std::ptr::from_mut::<T>(r), 1);
        &*r
    });
    r
}

/// Bytes in use in the current allocation target (the thread's arena or an entered region), for measurements.
pub fn arena_used_bytes() -> usize {
    with_arena(|a| a.used_ranges().iter().map(|&(_, len)| len).sum())
}

/// Compressed pointers: (bytes of the reserved range handed out as chunks now, how far into it chunks were ever
/// carved). `None` with plain pointers.
#[cfg_attr(
    compressed_ptrs,
    expect(
        clippy::unnecessary_wraps,
        reason = "Plain-pointer builds have no compressed reservation and return None through the same API."
    )
)]
pub fn reserve_stats() -> Option<(usize, usize)> {
    #[cfg(compressed_ptrs)]
    return Some((crate::reserve::reserved_in_use(), crate::reserve::reserved_high_water()));
    #[cfg(not(compressed_ptrs))]
    None
}

/// Checks that only the owner mutates shared arena objects.
///
/// Debug aid for the threading contract (checked builds only, opt-in with `TSRS_CHECK_SHARED=1`):
/// `freeze_shared_objects` records every arena allocation made so far (the parsed and bound program) as
/// shared, and `assert_not_shared` panics when a checker writes to such an object.
///
/// Release builds without `checked-cells` compile both to nothing.
pub mod shared_check {
    use crate::arena::Arena;
    use std::sync::{Mutex, OnceLock, RwLock};

    struct ArenaRef(&'static Arena);
    // SAFETY: only used to read chunk bounds while the owning threads are idle.
    unsafe impl Send for ArenaRef {}

    static ARENAS: Mutex<Vec<ArenaRef>> = Mutex::new(Vec::new());
    static FROZEN: RwLock<Vec<(usize, usize)>> = RwLock::new(Vec::new());

    #[cfg(any(debug_assertions, feature = "checked-cells"))]
    pub(super) fn register(arena: &'static Arena) {
        ARENAS.lock().unwrap().push(ArenaRef(arena));
    }

    #[inline]
    pub fn enabled() -> bool {
        static ENABLED: OnceLock<bool> = OnceLock::new();

        if !cfg!(any(debug_assertions, feature = "checked-cells")) {
            return false;
        }
        *ENABLED.get_or_init(|| std::env::var("TSRS_CHECK_SHARED").is_ok_and(|v| v == "1"))
    }

    /// Forgets the recorded shared objects (a new program is about to be bound).
    pub fn thaw() {
        FROZEN.write().unwrap().clear();
    }

    /// Call while no other thread allocates (between binding and checking).
    pub fn freeze_shared_objects() {
        if !enabled() {
            return;
        }
        let mut ranges = Vec::new();
        // The owning threads are idle; the chunk list is only read.
        ranges.extend(
            ARENAS
                .lock()
                .unwrap()
                .iter()
                .flat_map(|arena| arena.0.used_ranges())
                .map(|(ptr, len)| (ptr, ptr + len)),
        );
        ranges.sort_unstable();
        *FROZEN.write().unwrap() = ranges;
    }

    #[inline]
    pub(crate) fn assert_not_shared<T: ?Sized>(object: &T, what: &str) {
        if !enabled() {
            return;
        }
        let addr = std::ptr::from_ref::<T>(object).cast::<()>() as usize;
        let frozen = FROZEN.read().unwrap();
        let i = frozen.partition_point(|&(start, _)| start <= addr);
        assert!(
            !(i > 0 && addr < frozen[i - 1].1),
            "write to shared {what} at {addr:#x} after binding (threading contract, docs/PORTING.md)"
        );
    }
}

/// Where values go and how long they live: the allocator itself (one register where it is passed, nothing on a
/// dereference) and the lifetime of the borrow of its owner.
///
/// Invariant in `'a`, so a context cannot be stretched to a longer lifetime, and `!Send`, so one thread allocates
/// in an arena at a time. Values allocated through `Cx<'a>` are `Ptr<'a, T>`: the compiler rejects any use of them
/// after the owner is freed or reset (`arena::ScratchRegion`).
#[derive(Clone, Copy)]
pub struct Cx<'a> {
    arena: Option<&'a Arena>,
    _brand: std::marker::PhantomData<fn(&'a ()) -> &'a ()>,
    _one_thread: std::marker::PhantomData<*const ()>,
}

impl Cx<'static> {
    /// The context of the current allocation target, the arena `P::new` uses at each allocation
    /// (a region entered on the current thread, else the current thread's own arena), for an owner
    /// that may move between threads (`CheckerSlot`, `PooledChecker`) until regions hand out their
    /// own contexts (`ScratchRegion::cx`).
    pub fn current() -> Cx<'static> {
        Cx { arena: None, _brand: std::marker::PhantomData, _one_thread: std::marker::PhantomData }
    }
}

impl<'a> Cx<'a> {
    /// The context of an arena borrowed for `'a` (`arena::ScratchRegion::cx`).
    pub(crate) fn new(arena: &'a Arena) -> Cx<'a> {
        Cx {
            arena: Some(arena),
            _brand: std::marker::PhantomData,
            _one_thread: std::marker::PhantomData,
        }
    }

    #[inline]
    fn with<R>(self, f: impl FnOnce(&'a Arena) -> R) -> R {
        match self.arena {
            Some(arena) => f(arena),
            None => with_arena(|arena: &'static Arena| f(arena)),
        }
    }

    /// `value` in this context's arena.
    #[inline]
    pub fn alloc<T: 'a>(self, value: T) -> Ptr<'a, T> {
        self.with(|arena| {
            let r = arena.alloc_with(p_layout::<T>(), value);
            arena.track_drop(std::ptr::from_mut::<T>(r), 1);
            // SAFETY: a fresh block of this arena, laid out by `p_layout`; the arena lives as long as `'a` (the borrow
            // of its owner).
            unsafe { Ptr::from_arena(r) }
        })
    }

    /// `items` moved into this context's arena (the region runs their destructors when it is freed).
    #[inline]
    pub fn alloc_vec<T: 'a>(self, items: Vec<T>) -> &'a [T] {
        if items.is_empty() {
            return &[];
        }
        self.with(|arena| {
            let s = arena.alloc_vec(items);
            arena.track_drop(s.as_mut_ptr(), s.len());
            s
        })
    }

    /// A copy of `text` in this context's arena.
    #[inline]
    pub fn alloc_str(self, text: &str) -> &'a str {
        self.with(|arena| arena.alloc_str(text))
    }

    /// A copy of `items` in this context's arena.
    #[inline]
    pub fn alloc_slice<T: Copy + 'a>(self, items: &[T]) -> &'a [T] {
        if items.is_empty() {
            return &[];
        }
        self.with(|arena| arena.alloc_slice_copy(items))
    }
}

/// An exclusive, `Send`, non-`Copy` allocation context for a single owner (such as a `Checker`) that may move between
/// threads under exclusive access.
///
/// Unlike `Cx<'a>` (which is `Copy` and therefore `!Send`), at most one `ExclusiveCx<'a>` can borrow a `ScratchRegion`
/// at a time (`ScratchRegion::exclusive_cx`), it cannot be cloned, and it is `!Sync` so only the thread holding it can
/// allocate through `&ExclusiveCx<'a>`.
pub struct ExclusiveCx<'a> {
    region: Option<&'a crate::arena::Region>,
    _brand: std::marker::PhantomData<fn(&'a ()) -> &'a ()>,
    _not_sync: std::marker::PhantomData<std::cell::Cell<()>>,
}

impl ExclusiveCx<'static> {
    /// Dynamic current-target context (as `Cx::current()`), for a movable `'static` owner.
    pub fn current() -> ExclusiveCx<'static> {
        ExclusiveCx {
            region: None,
            _brand: std::marker::PhantomData,
            _not_sync: std::marker::PhantomData,
        }
    }
}

impl<'a> ExclusiveCx<'a> {
    #[inline]
    pub(crate) fn from_region(region: &'a crate::arena::Region) -> ExclusiveCx<'a> {
        ExclusiveCx {
            region: Some(region),
            _brand: std::marker::PhantomData,
            _not_sync: std::marker::PhantomData,
        }
    }

    #[inline]
    fn cx(&self) -> Cx<'a> {
        match self.region {
            Some(region) => Cx::new(region.arena()),
            None => Cx {
                arena: None,
                _brand: std::marker::PhantomData,
                _one_thread: std::marker::PhantomData,
            },
        }
    }

    /// `value` in this context's arena.
    #[inline]
    pub fn alloc<T: 'a>(&self, value: T) -> Ptr<'a, T> {
        self.cx().alloc(value)
    }

    /// `items` moved into this context's arena.
    #[inline]
    pub fn alloc_vec<T: 'a>(&self, items: Vec<T>) -> &'a [T] {
        self.cx().alloc_vec(items)
    }

    /// A copy of `text` in this context's arena.
    #[inline]
    pub fn alloc_str(&self, text: &str) -> &'a str {
        self.cx().alloc_str(text)
    }

    /// A copy of `items` in this context's arena.
    #[inline]
    pub fn alloc_slice<T: Copy + 'a>(&self, items: &[T]) -> &'a [T] {
        self.cx().alloc_slice(items)
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Cx<'_> {}
    impl Sealed for &super::ExclusiveCx<'_> {}
}

/// An allocation context for lifetime `'a`: either a thread-bound `Cx<'a>` or a borrow `&ExclusiveCx<'a>`.
pub trait AllocCx<'a>: Copy + sealed::Sealed {
    fn alloc<T: 'a>(self, value: T) -> Ptr<'a, T>;
    fn alloc_vec<T: 'a>(self, items: Vec<T>) -> &'a [T];
    fn alloc_str(self, text: &str) -> &'a str;
    fn alloc_slice<T: Copy + 'a>(self, items: &[T]) -> &'a [T];
}

impl<'a> AllocCx<'a> for Cx<'a> {
    #[inline]
    fn alloc<T: 'a>(self, value: T) -> Ptr<'a, T> {
        Cx::alloc(self, value)
    }
    #[inline]
    fn alloc_vec<T: 'a>(self, items: Vec<T>) -> &'a [T] {
        Cx::alloc_vec(self, items)
    }
    #[inline]
    fn alloc_str(self, text: &str) -> &'a str {
        Cx::alloc_str(self, text)
    }
    #[inline]
    fn alloc_slice<T: Copy + 'a>(self, items: &[T]) -> &'a [T] {
        Cx::alloc_slice(self, items)
    }
}

impl<'a> AllocCx<'a> for &ExclusiveCx<'a> {
    #[inline]
    fn alloc<T: 'a>(self, value: T) -> Ptr<'a, T> {
        ExclusiveCx::alloc(self, value)
    }
    #[inline]
    fn alloc_vec<T: 'a>(self, items: Vec<T>) -> &'a [T] {
        ExclusiveCx::alloc_vec(self, items)
    }
    #[inline]
    fn alloc_str(self, text: &str) -> &'a str {
        ExclusiveCx::alloc_str(self, text)
    }
    #[inline]
    fn alloc_slice<T: Copy + 'a>(self, items: &[T]) -> &'a [T] {
        ExclusiveCx::alloc_slice(self, items)
    }
}
