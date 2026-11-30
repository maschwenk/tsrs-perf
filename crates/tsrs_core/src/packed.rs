//! Packed headers and words, built only from real values.
//!
//! Their fields are private and they are built only from typed values, so what these types prove is type and tag
//! correctness: a word reads back as the type it was built from, and a header's link as its link type. That proof
//! lives here once instead of at each point of use (notes/safety-packed-words.md). What they do not prove is the
//! lifetime of memory that is freed (a region's handles may outlive it) or thread safety: both are inherited from
//! `P<T>` and the arena, unchanged, and belong to the memory-core work.
//!
//! - `LinkHeader<T, K, D>`: an optional parent link, two small enums and two flag bits in 8 bytes. With compressed
//!   handles these are four plain fields (`FieldHeader`: the enums are stored as enums, so reading one is a narrow
//!   load with no decode); with plain pointers (Windows) they share one word as before (`WordHeader`).
//! - `Headed<H, T>`: one allocation holding a header followed by its payload, handed out as a `P<H>`.
//! - `PEither<A, B>`: an optional `P<A>` or a `P<B>` in one word, the variant in a bit this module owns.
//! - `PWord<T>`: a `P<T>` with 19 bits of the caller's above it.
//! - `RefEither<A, B>`: an optional `&'static A` or `&'static B` in one address word, the variant kept while empty.
//!
//! Sites here (each with its invariant at the site): `WordHeader::link`, `k` and `d` (plain-pointer headers only),
//! `Headed::head_of`, `PEither::get`, `PWord::ptr`, `RefEither::get`, and the `PackEnum` contract.

use crate::OwnedCell;
use crate::ptr::P;
use crate::ptr::{AllocCx, Ptr};

/// An enum that `LinkHeader` can keep in a few bits of a word (plain-pointer builds only decode it).
///
/// # Safety
/// `Self` is a fieldless enum of 1 or 2 bytes whose discriminants are `0..2^BITS` (no gaps is not required, but
/// every value `to_bits` returns must be one), and `to_bits` returns the discriminant: a `u16` holding
/// `to_bits(x)`, read back as a `Self` of the same size, is `x`.
pub unsafe trait PackEnum: Copy + 'static {
    /// Bits a discriminant needs.
    const BITS: u32;
    /// The discriminant.
    fn to_bits(self) -> u16;
}

/// The two flag bits a `LinkHeader` keeps beside its fields.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HeaderFlag {
    /// Fixed at construction (`new`).
    A,
    /// Set later, once (`mark`).
    B,
}

/// An optional link to another arena value, a `K`, a `D` and two flags, in 8 bytes.
///
/// `FieldHeader` with compressed handles (the enums are fields, so reading one is a narrow load with no decode),
/// `WordHeader` with plain pointers (Windows), where an 8-byte link leaves no room for the fields. `K`, `D` and flag
/// `A` are fixed at construction;
/// the link and flag `B` are written through `&self` (cells). Both forms are always compiled (and tested); only this
/// choice depends on the build.
#[cfg(compressed_ptrs)]
pub type LinkHeader<T, K, D> = FieldHeader<T, K, D>;
#[cfg(not(compressed_ptrs))]
pub type LinkHeader<T, K, D> = WordHeader<T, K, D>;

/// `LinkHeader` as four plain fields: a byte of flags and a 4-byte link with compressed handles (16 bytes with plain
/// pointers, which is why they use `WordHeader`). No unsafe.
///
/// `repr(C)` with `K` first: in a header at offset 0 of its value (`Node`), `k()` is a load at the handle's address with
/// no offset, the same instruction count as the packed word's load and extract.
#[repr(C)]
pub struct FieldHeader<T: 'static, K: PackEnum, D: PackEnum> {
    k: K,
    d: D,
    flags: OwnedCell<u8>,
    link: OwnedCell<Option<P<T>>>,
}

impl<T: 'static, K: PackEnum, D: PackEnum> FieldHeader<T, K, D> {
    const FLAG_A: u8 = 1;
    const FLAG_B: u8 = 2;

    #[inline]
    pub const fn new(k: K, d: D, flag_a: bool) -> Self {
        FieldHeader {
            k,
            d,
            flags: OwnedCell::new(if flag_a { Self::FLAG_A } else { 0 }),
            link: OwnedCell::new(None),
        }
    }
    #[inline]
    pub fn k(&self) -> K {
        self.k
    }
    #[inline]
    pub fn d(&self) -> D {
        self.d
    }
    #[inline]
    pub fn link(&self) -> Option<P<T>> {
        self.link.get()
    }
    #[inline]
    pub fn set_link(&self, link: Option<P<T>>) {
        self.link.set(link);
    }
    #[inline]
    pub fn has(&self, flag: HeaderFlag) -> bool {
        self.flags.get() & Self::bit(flag) != 0
    }
    /// Sets flag `B` (flag `A` is fixed at construction).
    #[inline]
    pub fn mark(&self) {
        self.flags.set(self.flags.get() | Self::FLAG_B);
    }
    #[inline]
    const fn bit(flag: HeaderFlag) -> u8 {
        match flag {
            HeaderFlag::A => Self::FLAG_A,
            HeaderFlag::B => Self::FLAG_B,
        }
    }
}

/// `LinkHeader` as one word: the link in the low `PACK_BITS` bits (`P::pack`), then `K`, `D` and the two flags.
/// Fields private; only `new` writes `K` and `D`, only `set_link` writes the link.
///
/// Invariant in `T` (the `fn(..) -> ..` marker), as `FieldHeader` is through its cell: `set_link` writes through
/// `&self`, so a shared header must not be viewable at another link type (a covariant marker let `&WordHeader<A>`
/// become `&WordHeader<B>` for a subtype `A` of `B`, store a `P<B>` and read it back as a `P<A>`). The marker is `Send`
/// and `Sync` like the `Option<P<T>>` it replaces, so the header's thread traits do not change.
pub struct WordHeader<T: 'static, K: PackEnum, D: PackEnum>(
    OwnedCell<u64>,
    std::marker::PhantomData<(fn(Option<P<T>>) -> Option<P<T>>, K, D)>,
);

impl<T: 'static, K: PackEnum, D: PackEnum> WordHeader<T, K, D> {
    const K_SHIFT: u32 = crate::PACK_BITS;
    const D_SHIFT: u32 = Self::K_SHIFT + K::BITS;
    const FLAG_A: u64 = 1 << (Self::D_SHIFT + D::BITS);
    const FLAG_B: u64 = Self::FLAG_A << 1;
    const FITS: () = assert!(
        crate::PACK_BITS + K::BITS + D::BITS + 2 <= 64,
        "WordHeader: link, enums and flags do not fit in a word"
    );

    #[inline]
    pub fn new(k: K, d: D, flag_a: bool) -> Self {
        let () = Self::FITS;
        WordHeader(
            OwnedCell::new(
                ((k.to_bits() as u64) << Self::K_SHIFT)
                    | ((d.to_bits() as u64) << Self::D_SHIFT)
                    | if flag_a { Self::FLAG_A } else { 0 },
            ),
            std::marker::PhantomData,
        )
    }
    #[inline]
    pub fn k(&self) -> K {
        let v = field_bits(self.0.get(), Self::K_SHIFT, K::BITS);
        const { assert!(matches!(std::mem::size_of::<K>(), 1 | 2)) };
        // SAFETY: `new` stored `to_bits` of a `K` in these bits and nothing else writes them; by `PackEnum`'s contract
        // that is a discriminant of `K`, read at `K`'s size (1 or 2 bytes).
        unsafe {
            if std::mem::size_of::<K>() == 1 {
                std::mem::transmute_copy::<u8, K>(&(v as u8))
            } else {
                std::mem::transmute_copy::<u16, K>(&v)
            }
        }
    }
    #[inline]
    pub fn d(&self) -> D {
        let v = field_bits(self.0.get(), Self::D_SHIFT, D::BITS);
        const { assert!(matches!(std::mem::size_of::<D>(), 1 | 2)) };
        // SAFETY: as in `k`, for the `D` that `new` stored.
        unsafe {
            if std::mem::size_of::<D>() == 1 {
                std::mem::transmute_copy::<u8, D>(&(v as u8))
            } else {
                std::mem::transmute_copy::<u16, D>(&v)
            }
        }
    }
    #[inline]
    pub fn link(&self) -> Option<P<T>> {
        // SAFETY: the low bits are 0 or were stored by `set_link` from a live `P<T>` (`pack`); arena values are
        // never moved, and the link's owner keeps its target alive (this type's only writer of those bits).
        unsafe { P::unpack_opt(self.0.get() & LINK_BITS) }
    }
    #[inline]
    pub fn set_link(&self, link: Option<P<T>>) {
        self.0.set(self.0.get() & !LINK_BITS | P::pack_opt(link));
    }
    #[inline]
    pub fn has(&self, flag: HeaderFlag) -> bool {
        self.0.get() & Self::bit(flag) != 0
    }
    /// Sets flag `B` (flag `A` is fixed at construction).
    #[inline]
    pub fn mark(&self) {
        self.0.set(self.0.get() | Self::FLAG_B);
    }
    #[inline]
    const fn bit(flag: HeaderFlag) -> u64 {
        match flag {
            HeaderFlag::A => Self::FLAG_A,
            HeaderFlag::B => Self::FLAG_B,
        }
    }
}

/// The `bits` bits of `w` from `shift` up.
#[inline]
const fn field_bits(w: u64, shift: u32, bits: u32) -> u16 {
    ((w >> shift) & ((1 << bits) - 1)) as u16
}

/// One arena allocation: a header, then its payload.
///
/// `repr(C)`: the header at offset 0, the payload at `offset_of!(Headed<H, T>, data)`. The fields are public: a
/// `Headed` value is harmless on its own, and the
/// cast in `alloc` from the `Headed` to its header is correct for any `H` and `T` (layout only; the handle's lifetime
/// is `P::new`'s).
#[repr(C)]
pub struct Headed<H, T> {
    pub head: H,
    pub data: T,
}

impl<H, T> Headed<H, T> {
    /// Allocates `head` followed by `tail` in the current arena (`Ptr::new_current`, or `Ptr::new_scratch` when
    /// `scratch`) and returns the header. As with `P::new`, the arena registers the value's destructor: a region runs
    /// it when the region is freed; a thread arena never does. The handle's lifetime follows `P::new`'s contract.
    #[inline]
    pub fn alloc<'a>(scratch: bool, head: H, tail: T) -> Ptr<'a, H>
    where
        H: 'a,
        T: 'a,
    {
        Self::head_of(Ptr::new_in(scratch, Headed { head, data: tail }))
    }

    /// `alloc` in the current arena.
    #[inline]
    pub fn alloc_plain<'a>(head: H, tail: T) -> Ptr<'a, H>
    where
        H: 'a,
        T: 'a,
    {
        Self::head_of(Ptr::new_current(Headed { head, data: tail }))
    }

    /// Bytes from the header to the payload.
    pub const TAIL_OFFSET: usize = std::mem::offset_of!(Headed<H, T>, data);

    /// `alloc` in `cx`'s arena; the header's handle has the context's lifetime.
    #[inline]
    pub fn alloc_in<'a>(cx: impl AllocCx<'a>, head: H, tail: T) -> Ptr<'a, H>
    where
        H: 'a,
        T: 'a,
    {
        Self::head_of(cx.alloc(Headed { head, data: tail }))
    }

    #[inline]
    fn head_of<'a>(p: Ptr<'a, Headed<H, T>>) -> Ptr<'a, H>
    where
        H: 'a,
        T: 'a,
    {
        // SAFETY: `Headed` is `repr(C)` with `head` first, so the allocation's address is its header's.
        unsafe { p.cast::<H>() }
    }
}

/// Mask of the bits of a word that `P::pack` uses.
const LINK_BITS: u64 = (1 << crate::PACK_BITS) - 1;

/// What a `PEither` holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Either<A, B> {
    A(A),
    B(B),
}

/// An optional `Ptr<'a, A>` or a `Ptr<'b, B>` in one word.
///
/// The handle is in the low `PACK_BITS` bits (`P::pack`), with bit 63 set for `B`. Built only from real handles, so
/// `get` needs no type or tag argument from its caller. `Default` is `A(None)`.
pub struct PEitherIn<'a, 'b, A: 'a, B: 'b>(u64, std::marker::PhantomData<(Ptr<'a, A>, Ptr<'b, B>)>);

/// `PEitherIn` of `'static` handles.
pub type PEither<A, B> = PEitherIn<'static, 'static, A, B>;

impl<'a, 'b, A, B> PEitherIn<'a, 'b, A, B> {
    const B_BIT: u64 = 1 << 63;
    /// `P::pack` keeps only 8-aligned plain pointers on 64-bit targets (compressed handles are 8-aligned by
    /// construction, and 32-bit addresses fit unshifted).
    const PACKABLE: () = assert!(
        cfg!(any(compressed_ptrs, target_pointer_width = "32"))
            || (std::mem::align_of::<A>() >= 8 && std::mem::align_of::<B>() >= 8)
    );

    #[inline]
    pub fn a(a: Option<Ptr<'a, A>>) -> Self {
        let () = Self::PACKABLE;
        PEitherIn(Ptr::pack_opt(a), std::marker::PhantomData)
    }
    #[inline]
    pub fn b(b: Ptr<'b, B>) -> Self {
        let () = Self::PACKABLE;
        PEitherIn(b.pack() | Self::B_BIT, std::marker::PhantomData)
    }
    #[inline]
    pub fn get(self) -> Either<Option<Ptr<'a, A>>, Ptr<'b, B>> {
        if self.0 & Self::B_BIT != 0 {
            // SAFETY: bit 63 is set only by `b`, which stored `pack` of a live `Ptr<'b, B>` in the low bits; arena values are
            // never moved, and the word's owner keeps its target alive.
            Either::B(unsafe { Ptr::unpack(self.0 & LINK_BITS) })
        } else {
            // SAFETY: with bit 63 clear the word was written by `a`: 0, or `pack` of a live `Ptr<'a, A>`.
            Either::A(unsafe { Ptr::unpack_opt(self.0) })
        }
    }
    /// The `B`, if this holds one.
    #[inline]
    pub fn b_opt(self) -> Option<Ptr<'b, B>> {
        match self.get() {
            Either::B(b) => Some(b),
            Either::A(_) => None,
        }
    }
}

impl<A, B> Clone for PEitherIn<'_, '_, A, B> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<A, B> Copy for PEitherIn<'_, '_, A, B> {}
impl<A, B> Default for PEitherIn<'_, '_, A, B> {
    #[inline]
    fn default() -> Self {
        PEitherIn::a(None)
    }
}
impl<A, B> PartialEq for PEitherIn<'_, '_, A, B> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

/// A `P<T>` in the low `PACK_BITS` bits of a word, with `64 - PACK_BITS` (19) bits above it that belong to the
/// caller. Built only from a real handle, so `ptr` needs no type or tag argument from its caller.
pub struct PWord<T: 'static>(u64, std::marker::PhantomData<P<T>>);

impl<T> PWord<T> {
    /// Bits above the handle that the caller may use (`hi`).
    pub const HI_BITS: u32 = 64 - crate::PACK_BITS;
    /// As for `PEither`.
    const PACKABLE: () = assert!(
        cfg!(any(compressed_ptrs, target_pointer_width = "32")) || std::mem::align_of::<T>() >= 8
    );

    /// `p`, with `hi` (below `2^HI_BITS`) above it.
    #[inline]
    pub fn new(p: P<T>, hi: u64) -> Self {
        let () = Self::PACKABLE;
        debug_assert_eq!(hi >> Self::HI_BITS, 0);
        PWord(p.pack() | (hi << crate::PACK_BITS), std::marker::PhantomData)
    }
    #[inline]
    pub fn ptr(self) -> P<T> {
        // SAFETY: the low bits were stored by `new` from a live `P<T>`; arena values are never moved, and the word's
        // owner keeps its target alive.
        unsafe { P::unpack(self.0 & LINK_BITS) }
    }
    #[inline]
    pub fn hi(self) -> u64 {
        self.0 >> crate::PACK_BITS
    }
    /// The whole word (for hashing and equality; it cannot be turned back into a `PWord`).
    #[inline]
    pub fn bits(self) -> u64 {
        self.0
    }
}

impl<T> Clone for PWord<T> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for PWord<T> {}

/// An optional `&'static A` or an optional `&'static B` in one address-sized word.
///
/// The address, with bit 0 set for `B` (both are at least 2-aligned). `B(None)` is the word 1, so the variant is
/// kept while nothing is stored. Built only from real references, so `get` needs no type or tag argument from its caller.
pub struct RefEitherIn<'a, A: 'a, B: 'a>(usize, std::marker::PhantomData<(&'a A, &'a B)>);

impl<'a, A, B> RefEitherIn<'a, A, B> {
    const B_BIT: usize = 1;
    const ALIGNED: () = assert!(std::mem::align_of::<A>() >= 2 && std::mem::align_of::<B>() >= 2);

    #[inline]
    pub fn a(a: Option<&'a A>) -> Self {
        let () = Self::ALIGNED;
        RefEitherIn(
            a.map_or(0, |r| std::ptr::from_ref(r).expose_provenance()),
            std::marker::PhantomData,
        )
    }
    #[inline]
    pub fn b(b: Option<&'a B>) -> Self {
        let () = Self::ALIGNED;
        RefEitherIn(
            b.map_or(0, |r| std::ptr::from_ref(r).expose_provenance()) | Self::B_BIT,
            std::marker::PhantomData,
        )
    }
    #[inline]
    pub fn is_b(self) -> bool {
        self.0 & Self::B_BIT != 0
    }
    #[inline]
    pub fn get(self) -> Either<Option<&'a A>, Option<&'a B>> {
        let addr = self.0 & !Self::B_BIT;
        let p = std::ptr::with_exposed_provenance::<u8>(addr);
        if addr == 0 {
            return if self.is_b() { Either::B(None) } else { Either::A(None) };
        }
        if self.is_b() {
            // SAFETY: bit 0 is set only by `b`, which exposed this address from a `&'a B` (only `a` and `b` write
            // the private word); a `'static` reference stays valid.
            Either::B(Some(unsafe { &*p.cast::<B>() }))
        } else {
            // SAFETY: with bit 0 clear the address was exposed by `a` from a `&'a A`.
            Either::A(Some(unsafe { &*p.cast::<A>() }))
        }
    }
    /// The `A`, if this is an `A` and holds one.
    #[inline]
    pub fn a_opt(self) -> Option<&'a A> {
        match self.get() {
            Either::A(a) => a,
            Either::B(_) => None,
        }
    }
    /// The `B`, if this is a `B` and holds one.
    #[inline]
    pub fn b_opt(self) -> Option<&'a B> {
        match self.get() {
            Either::B(b) => b,
            Either::A(_) => None,
        }
    }
}

impl<A, B> Clone for RefEitherIn<'_, A, B> {
    #[inline]
    fn clone(&self) -> Self {
        *self
    }
}
impl<A, B> Copy for RefEitherIn<'_, A, B> {}

/// `RefEitherIn` of `'static` references.
pub type RefEither<A, B> = RefEitherIn<'static, A, B>;
