// tsrs_core::packed: every packed type reads back exactly what it was built from. Also run under Miri, where the
// compressed handles live in the reservation's Miri test base (reserve.rs), so these exercise the shipped handle path:
//   cargo miri test -p tsrs_core --test integration packed_test::
use std::cell::Cell;
use tsrs_core::P;
use tsrs_core::packed::{Either, Headed, PEither, PWord, RefEither};

/// 8-aligned, as `P::pack` needs of plain pointers on 64-bit targets.
#[derive(Default)]
#[repr(align(8))]
struct Head {
    n: Cell<u32>,
}

struct Body {
    a: u64,
    b: Cell<Option<P<Head>>>,
}

struct Other {
    x: u16,
}

/// Fewer iterations under Miri, which runs each about a thousand times slower.
const fn scale(native: u64, miri: u64) -> u64 {
    if cfg!(miri) { miri } else { native }
}

#[test]
fn headed_hands_out_its_header() {
    let mut heads = Vec::new();
    for i in 0..scale(1000, 20) as u32 {
        let h = Headed::alloc(
            i % 2 == 0,
            Head { n: Cell::new(i) },
            Body { a: u64::from(i) * 3, b: Cell::new(None) },
        );
        h.n.set(h.n.get() + 1);
        heads.push(h);
    }
    for (i, h) in heads.iter().enumerate() {
        assert_eq!(h.n.get(), i as u32 + 1);
    }
    let plain = Headed::alloc_plain(Head::default(), Other { x: 7 });
    assert_eq!(plain.n.get(), 0);
    assert_eq!(Headed::<Head, Other>::TAIL_OFFSET, std::mem::offset_of!(Headed<Head, Other>, data));
}

#[test]
fn peither_round_trips() {
    let heads: Vec<P<Head>> =
        (0..scale(500, 10)).map(|i| P::new(Head { n: Cell::new(i as u32) })).collect();
    let bodies: Vec<P<Body>> =
        (0..scale(500, 10)).map(|i| P::new(Body { a: i, b: Cell::new(None) })).collect();
    assert!(matches!(PEither::<Head, Body>::default().get(), Either::A(None)));
    for (&h, &b) in heads.iter().zip(&bodies) {
        b.b.set(Some(h));
        let wa = PEither::<Head, Body>::a(Some(h));
        let wb = PEither::<Head, Body>::b(b);
        match wa.get() {
            Either::A(Some(x)) => assert_eq!(x, h),
            _ => panic!("A(Some) read back as something else"),
        }
        match wb.get() {
            Either::B(x) => {
                assert_eq!(x, b);
                assert_eq!(x.b.get(), Some(h));
            }
            Either::A(_) => panic!("B read back as A"),
        }
        assert_eq!(wa.b_opt(), None);
        assert_eq!(wb.b_opt(), Some(b));
        assert!(wa == PEither::a(Some(h)) && wa != wb);
    }
}

#[test]
fn pword_keeps_handle_and_high_bits() {
    let ps: Vec<P<Head>> =
        (0..scale(64, 4)).map(|i| P::new(Head { n: Cell::new(i as u32) })).collect();
    // Natively, all 2^19 high-bit patterns on the first handle and every 61st (plus the edges) on the others; a sample
    // under Miri.
    let max = (1u64 << PWord::<Head>::HI_BITS) - 1;
    for (i, &p) in ps.iter().enumerate() {
        let step = if cfg!(miri) {
            40_009
        } else if i == 0 {
            1
        } else {
            61
        };
        let mut hi = 0;
        loop {
            let w = PWord::new(p, hi);
            assert_eq!(w.ptr(), p);
            assert_eq!(w.hi(), hi);
            assert_eq!(w.ptr().n.get(), p.n.get());
            if hi == max {
                break;
            }
            hi = (hi + step).min(max);
        }
    }
}

#[test]
fn ref_either_keeps_the_variant_without_a_target() {
    let a: &'static Body = P::new(Body { a: 11, b: Cell::new(None) }).get();
    let b: &'static Other = P::new(Other { x: 5 }).get();
    let none_a = RefEither::<Body, Other>::a(None);
    let none_b = RefEither::<Body, Other>::b(None);
    assert!(!none_a.is_b() && none_b.is_b());
    assert!(matches!(none_a.get(), Either::A(None)));
    assert!(matches!(none_b.get(), Either::B(None)));
    let wa = RefEither::<Body, Other>::a(Some(a));
    let wb = RefEither::<Body, Other>::b(Some(b));
    assert_eq!(wa.a_opt().map(|r| r.a), Some(11));
    assert!(wa.b_opt().is_none());
    assert_eq!(wb.b_opt().map(|r| r.x), Some(5));
    assert!(wb.a_opt().is_none());
    assert!(std::ptr::eq(wa.a_opt().unwrap(), a) && std::ptr::eq(wb.b_opt().unwrap(), b));
}

/// With compressed handles a reference becomes a handle only if it lies in the reservation: a static and a separate
/// heap allocation are rejected, natively and on the Miri test base (whose range is its real length).
#[cfg(compressed_ptrs)]
#[test]
fn from_static_rejects_references_outside_the_arena() {
    static OUTSIDE: u64 = 7;
    let inside: &'static u64 = P::new(5u64).get();
    assert_eq!(*P::from_static(inside), 5);
    let heap: &'static u64 = Box::leak(Box::new(9u64));
    assert!(std::panic::catch_unwind(|| P::from_static(&OUTSIDE)).is_err());
    assert!(std::panic::catch_unwind(|| P::from_static(heap)).is_err());
}
