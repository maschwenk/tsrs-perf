use tsrs_core::frozen::*;

#[test]
fn borrow_and_mutate() {
    let c = FrozenCell::new(vec![1]);
    c.borrow_mut().push(2);
    assert_eq!(&*c.borrow(), &[1, 2]);
    let a = c.borrow();
    let b = c.borrow();
    assert_eq!(a.len() + b.len(), 4);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "FrozenCell already borrowed")]
fn aliasing_is_detected() {
    let c = FrozenCell::new(vec![1]);
    let _r = c.borrow();
    c.borrow_mut().push(2);
}

#[cfg(all(unix, feature = "shared-graph"))]
#[cfg_attr(miri, ignore = "the protected arena test runs in its own process")]
#[test]
fn frozen_seed_table_allows_concurrent_readers() {
    use tsrs_core::arena::Region;
    use tsrs_core::{P, sharedgraph};

    // Like a batch seed, the published region lives for the rest of this process.
    static SEED: std::sync::OnceLock<Region> = std::sync::OnceLock::new();
    if !crate::isolated::in_child("frozen_test::frozen_seed_table_allows_concurrent_readers") {
        return;
    }
    let region = SEED.get_or_init(|| Region::new_scratch(1 << 20));
    let cell = {
        let _scope = region.enter();
        sharedgraph::set_seed_thread(true);
        let cell = P::new(FrozenCell::new_in_arena(7u64));
        sharedgraph::set_seed_thread(false);
        cell
    };
    sharedgraph::freeze(&region.chunks());
    assert!(sharedgraph::frozen(cell.get()));
    let first = cell.borrow();
    std::thread::scope(|scope| {
        scope.spawn(|| assert_eq!(*cell.borrow(), *first));
    });
    drop(first);
    let write = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(cell.borrow_mut())));
    assert!(write.is_err());
}
