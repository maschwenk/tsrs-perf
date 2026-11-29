use std::cell::{Cell, RefCell};

use tsrs_core::{P, Pool, Reuse, arena_checkpoint, arena_pin, arena_rewind};

/// An all-cell object, recycled the way the checker recycles mappers (two words written as a pair).
#[derive(Default)]
struct Pair {
    a: Cell<u64>,
    b: Cell<u64>,
}

impl Pair {
    fn new(a: u64, b: u64) -> Pair {
        Pair { a: Cell::new(a), b: Cell::new(b) }
    }
}

impl Reuse for Pair {
    fn reuse(&self, value: Self) {
        let Pair { a, b } = value;
        self.a.reuse(a);
        self.b.reuse(b);
    }
}

#[test]
fn pool_reuses_objects_of_the_same_type_in_place() {
    let pool = Pool::<Pair>::new();
    let a = pool.take(Pair::new(1, 2));
    let addr = a.addr();
    pool.give(a);
    let b = pool.take(Pair::new(3, 4));
    assert_eq!(b.addr(), addr);
    assert_eq!((b.a.get(), b.b.get()), (3, 4));
    // Empty again: the next one is fresh.
    let c = pool.take(Pair::new(5, 6));
    assert_ne!(c.addr(), addr);
}

/// The shape of the old use-after-free (notes/fix-arena-recycle-uaf.md): a callee recycles a block that it received
/// as a protected reference parameter, and the block is reused while that reference is still live. The free list
/// wrote its link through a raw pointer into memory the reference protected (undefined behaviour; LLVM deleted the
/// write). The pool resets the object through its cells, which a shared reference allows: under Miri (Tree or Stacked
/// Borrows) this is defined, and the stale reference reads the next object, a valid `Pair`.
#[test]
fn a_stale_reference_parameter_reads_the_next_object() {
    fn recycle_and_reuse(pool: &Pool<Pair>, stale: &'static Pair, handle: P<Pair>) -> (u64, u64) {
        pool.give(handle);
        let next = pool.take(Pair::new(7, 8));
        assert_eq!(next.addr(), handle.addr());
        (stale.a.get(), stale.b.get())
    }
    let pool = Pool::<Pair>::new();
    let p = pool.take(Pair::new(1, 2));
    assert_eq!(recycle_and_reuse(&pool, p.get(), p), (7, 8));
}

/// A recycled candidate list (`RefCell<Vec<_>>`, the inference infos' `LazyVec` cells): resetting it while a stale
/// borrow of the old list is alive panics (a check) instead of overwriting the borrowed vector.
#[test]
fn pool_reset_of_a_borrowed_list_panics() {
    let pool = Pool::<RefCell<Vec<u32>>>::new();
    let list = pool.take(RefCell::new(vec![1, 2]));
    pool.give(list);
    let stale = list.borrow();
    let reset =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pool.take(RefCell::new(vec![3]))));
    assert!(reset.is_err());
    assert_eq!(*stale, [1, 2]);
}

/// A block is reused only while the arena it lives in is current: a block of a region given while the thread arena
/// is current is not kept, and a region's pooled blocks are not handed out after the region is gone.
#[test]
fn pool_never_hands_out_a_block_of_another_arena() {
    use tsrs_core::arena::Region;
    let pool = Pool::<Pair>::new();
    let region = Region::new(4096);
    let (in_region, region_addr) = {
        let _scope = region.enter();
        let p = pool.take(Pair::new(1, 2));
        (p, p.addr())
    };
    // Given under the thread arena: not kept.
    pool.give(in_region);
    let fresh = pool.take(Pair::new(3, 4));
    assert_ne!(fresh.addr(), region_addr);
    // Given under its own region, then the region is freed: the pool's tag no longer matches anything current.
    {
        let _scope = region.enter();
        let p = pool.take(Pair::new(5, 6));
        pool.give(p);
    }
    drop(region);
    let after = pool.take(Pair::new(7, 8));
    assert!(tsrs_core::arena::Region::containing(after.addr()).is_none());
    assert_eq!((after.a.get(), after.b.get()), (7, 8));
}

/// A block given to a pool after a checkpoint stops the rewind (it could otherwise be handed out again while the
/// rewound range is reused for other values).
#[test]
fn rewind_is_skipped_after_a_block_is_pooled() {
    let pool = Pool::<Pair>::new();
    let cp = arena_checkpoint();
    let spec = pool.take(Pair::new(1, 2));
    pool.give(spec);
    arena_rewind(cp);
    let next = P::new(Pair::new(3, 4));
    assert_ne!(next.addr(), spec.addr());
    let reused = pool.take(Pair::new(5, 6));
    assert_eq!(reused.addr(), spec.addr());
}

#[test]
fn rewind_discards_speculative_allocations_unless_pinned() {
    let before = P::new(1u64);
    let cp = arena_checkpoint();
    let spec = P::new(2u64).addr();
    arena_rewind(cp);
    let after = P::new(3u64);
    assert_eq!(after.addr(), spec);
    assert_eq!((*before, *after), (1, 3));

    let cp = arena_checkpoint();
    let kept = P::new(4u64);
    arena_pin();
    arena_rewind(cp);
    let next = P::new(5u64);
    assert_ne!(next.addr(), kept.addr());
    assert_eq!(*kept, 4);
}

#[test]
fn region_scopes_route_allocations_and_free_drops_values() {
    use std::rc::Rc;
    use tsrs_core::arena::{Region, enter_owner, enter_thread_arena};
    let outside = P::new(1u64);
    let counter = Rc::new(());
    let region = Region::new(4096);
    let (inside, nested_outside, inner) = {
        let _scope = region.enter();
        let inside = P::new(Rc::clone(&counter));
        let v = tsrs_core::alloc_vec(vec![Rc::clone(&counter), Rc::clone(&counter)]);
        assert_eq!(v.len(), 2);
        let nested_outside = {
            let _global = enter_thread_arena();
            P::new(2u64)
        };
        let inner = Region::new(4096);
        {
            let _s = inner.enter();
            let x = P::new(3u64);
            assert!(Region::containing(x.addr()).unwrap().ptr_eq(&inner));
            // Owner routing back into the outer region from inside another one.
            let _o = enter_owner(inside.addr());
            let y = P::new(4u64);
            assert!(Region::containing(y.addr()).unwrap().ptr_eq(&region));
        }
        (inside.addr(), nested_outside, P::new(5u64))
    };
    assert!(Region::containing(outside.addr()).is_none());
    assert!(Region::containing(nested_outside.addr()).is_none());
    assert!(Region::containing(inner.addr()).unwrap().ptr_eq(&region));
    assert!(Region::containing(inside).unwrap().ptr_eq(&region));
    assert_eq!(Rc::strong_count(&counter), 4);
    drop(region);
    assert!(Region::containing(inside).is_none());
    assert_eq!(Rc::strong_count(&counter), 1);
    // Back on the thread arena.
    assert!(Region::containing(P::new(6u64).addr()).is_none());
    assert_eq!((*outside, *nested_outside), (1, 2));
}

#[test]
fn nested_scratch_regions_escape_past_all_of_them() {
    use tsrs_core::arena::{Region, escape_scratch, escape_scratch_one_level};
    // A checker in a scratch region of its own emits a file in a nested scratch region: the checker's data
    // escapes the file's region into the checker's, diagnostics escape both.
    let outer = Region::new(4096);
    let checker = Region::new(4096);
    let file = Region::new(4096);
    let _o = outer.enter();
    let _c = checker.enter_scratch();
    {
        let _f = file.enter_scratch();
        assert!(Region::containing(P::new(1u64).addr()).unwrap().ptr_eq(&file));
        {
            let _e = escape_scratch_one_level().unwrap();
            assert!(Region::containing(P::new(2u64).addr()).unwrap().ptr_eq(&checker));
            let _d = escape_scratch().unwrap();
            assert!(Region::containing(P::new(3u64).addr()).unwrap().ptr_eq(&outer));
        }
        let _d = escape_scratch().unwrap();
        assert!(Region::containing(P::new(4u64).addr()).unwrap().ptr_eq(&outer));
    }
    // Back in the checker's region alone: both escapes lead to the same target.
    let _e = escape_scratch().unwrap();
    assert!(escape_scratch_one_level().is_none());
    assert!(Region::containing(P::new(5u64).addr()).unwrap().ptr_eq(&outer));
}

#[test]
fn scratch_regions_route_escapes_to_the_outer_target() {
    use tsrs_core::arena::{Region, enter_thread_arena, escape_scratch, scratch_active};
    let outer = Region::new(4096);
    let scratch = Region::new(4096);
    let _o = outer.enter();
    assert!(!scratch_active() && escape_scratch().is_none());
    {
        let _s = scratch.enter_scratch();
        assert!(scratch_active());
        assert!(Region::containing(P::new(1u64).addr()).unwrap().ptr_eq(&scratch));
        {
            let _e = escape_scratch().unwrap();
            // Already escaped: no second scope.
            assert!(escape_scratch().is_none());
            assert!(Region::containing(P::new(2u64).addr()).unwrap().ptr_eq(&outer));
            // Scratch allocations while escaped.
            assert!(Region::containing(P::new_scratch(3u64).addr()).unwrap().ptr_eq(&scratch));
            assert!(
                Region::containing(tsrs_core::alloc_str_scratch("abc").as_ptr() as usize)
                    .unwrap()
                    .ptr_eq(&scratch)
            );
            // A scope pushed and popped inside the escape restores the escape's target, not the scratch region.
            drop(enter_thread_arena());
            assert!(Region::containing(P::new(4u64).addr()).unwrap().ptr_eq(&outer));
        }
        assert!(Region::containing(P::new(5u64).addr()).unwrap().ptr_eq(&scratch));
    }
    assert!(!scratch_active());
    assert!(Region::containing(P::new(6u64).addr()).unwrap().ptr_eq(&outer));
    // Without a scratch region, `new_scratch` is `new`.
    assert!(Region::containing(P::new_scratch(7u64).addr()).unwrap().ptr_eq(&outer));
}

/// A retired region's range is never handed out again (fileregions.rs in `tsrs_compiler` frees a checked
/// file's tree while caches keyed by the address of a node in it may keep stale entries): no later chunk,
/// of any arena or region on any thread, overlaps it.
#[cfg(compressed_ptrs)]
#[test]
fn retired_regions_are_never_reused() {
    use tsrs_core::arena::Region;
    // More than a quarter of a slab: the region's chunk is a slab of its own, which a plain free would give back
    // to the reservation (or the slab cache) for reuse.
    const SIZE: usize = 1 << 20;
    let retired = Region::new(SIZE);
    let first = {
        let _s = retired.enter();
        P::new([1u64; 8]).addr()
    };
    let range = first..first + retired.allocated_bytes();
    retired.retire_on_free();
    drop(retired);
    let mut later = Vec::new();
    for i in 0..32u64 {
        let r = Region::new(SIZE);
        {
            let _s = r.enter();
            let p = P::new([i; 8]);
            assert!(!range.contains(&p.addr()), "a retired region's range was reused");
        }
        later.push(r);
    }
    let big = tsrs_core::alloc_slice(&vec![0u8; 4 * SIZE]);
    assert!(
        !range.contains(&(big.as_ptr() as usize))
            && !range.contains(&(big.as_ptr() as usize + big.len() - 1))
    );
    drop(later);
}

#[test]
fn small_regions_share_slabs_and_trim() {
    use tsrs_core::arena::Region;
    let a = Region::new(64 << 10);
    let x = {
        let _s = a.enter();
        P::new([7u64; 4])
    };
    a.trim();
    assert!(a.allocated_bytes() < 1024);
    let b = Region::new(64 << 10);
    let y = {
        let _s = b.enter();
        P::new([8u64; 4])
    };
    // Carved right after `a`'s trimmed chunk.
    assert!(y.addr() > x.addr() && y.addr() - x.addr() < 1024);
    assert_eq!((*x, *y), ([7; 4], [8; 4]));
    drop(a);
    assert!(Region::containing(y.addr()).unwrap().ptr_eq(&b));
    assert_eq!(*y, [8; 4]);
}

/// A registered region in the large slabs (`Region::new_in_large_slabs`, which a build uses for the files it shares)
/// is found by address beside standard-slab regions on the same thread, keeps its values across their frees and its
/// own trim, and leaves the registry when dropped.
#[test]
fn large_slab_regions_stay_registered_beside_standard_slab_regions() {
    use tsrs_core::arena::Region;
    let short = Region::new(64 << 10);
    let long = Region::new_in_large_slabs(4 << 10);
    let (x, y) = {
        let _s = short.enter();
        let x = P::new([1u64; 4]);
        let _l = long.enter();
        (x, P::new([2u64; 4]))
    };
    assert!(Region::containing(x.addr()).unwrap().ptr_eq(&short));
    assert!(Region::containing(y.addr()).unwrap().ptr_eq(&long));
    drop(short);
    long.trim();
    assert!(Region::containing(y.addr()).unwrap().ptr_eq(&long));
    assert_eq!(*y, [2; 4]);
    let addr = y.addr();
    drop(long);
    assert!(Region::containing(addr).is_none());
}

/// What one thread's resident memory grows by over `cycles` short-lived regions, each of which leaves one small
/// region made by `long_lived` behind (as a `tsc -b` builder leaves a shared declaration file behind each program).
fn growth(long_lived: fn(usize) -> tsrs_core::arena::Region, cycles: usize) -> usize {
    use tsrs_core::arena::Region;
    std::thread::spawn(move || {
        let resident = || {
            std::thread::sleep(std::time::Duration::from_millis(10));
            tsrs_core::memsplit::process_memory()
        };
        let before = resident();
        let mut kept = Vec::with_capacity(cycles);
        for i in 0..cycles {
            let short = Region::new_scratch(48 << 10);
            {
                let _s = short.enter();
                let data = tsrs_core::alloc_slice(&vec![i as u8; 40 << 10]);
                assert_eq!(data[0], i as u8);
            }
            let long = long_lived(4 << 10);
            {
                let _s = long.enter();
                P::new([i as u64; 8]);
            }
            long.trim();
            kept.push(long);
            drop(short);
        }
        let after = resident();
        drop(kept);
        after.saturating_sub(before)
    })
    .join()
    .unwrap()
}

/// A region that outlives the regions made around it on the same thread must not keep their standard slabs
/// resident once they are freed: `Region::new_in_large_slabs` carves it from the thread's large slabs. Made with
/// `Region::new`, each such region sits in a standard slab beside the freed regions and keeps it.
#[test]
#[cfg_attr(
    miri,
    ignore = "re-runs itself in a child process and measures resident memory, which Miri's isolation forbids"
)]
fn long_lived_regions_in_large_slabs_do_not_keep_freed_slabs() {
    const CYCLES: usize = 4096;
    // The measure needs freed slabs to be reused, which `TSRS_ARENA_POISON=1` turns off.
    if std::env::var_os("TSRS_ARENA_POISON").is_some_and(|v| v == "1")
        || !crate::isolated::in_child(
            "arena_test::long_lived_regions_in_large_slabs_do_not_keep_freed_slabs",
        )
    {
        return;
    }
    let separate = growth(tsrs_core::arena::Region::new_in_large_slabs, CYCLES);
    let shared = growth(tsrs_core::arena::Region::new, CYCLES);
    // 4,096 cycles of 40 KiB: about 160 MiB if every freed slab stays; the long-lived regions themselves are 16 MiB.
    assert!(
        shared > 100 << 20,
        "regions in standard slabs should keep the freed slabs (grew {} MiB)",
        shared >> 20
    );
    assert!(
        separate < shared / 3,
        "large slabs grew {} MiB, standard slabs {} MiB",
        separate >> 20,
        shared >> 20
    );
}
