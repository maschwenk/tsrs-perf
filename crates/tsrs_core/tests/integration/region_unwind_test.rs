//! A retired region (`Region::retire_on_free`) never hands its address range out again, even when its free unwinds:
//! a panicking `on_free` callback or a panicking destructor of a value stored in it. Runs alone in a child process
//! (the slab cache is process-wide). Compressed pointers only: there, a released standard slab goes to the cache and
//! the next region would get its address back.

use std::panic::{AssertUnwindSafe, catch_unwind};
use tsrs_core::P;
use tsrs_core::arena::Region;

/// A region whose first chunk is a whole standard slab of its own (1 MiB, more than a quarter of a slab).
fn dedicated_region() -> Region {
    let region = Region::new_scratch(1 << 20);
    region.retire_on_free();
    region
}

fn first_chunk(region: &Region) -> (usize, usize) {
    region.chunks()[0]
}

fn assert_not_reused(old: (usize, usize)) {
    // Several fresh regions of the same size: a slab released to the cache would come back here.
    let fresh: Vec<Region> =
        std::iter::repeat_with(|| Region::new_scratch(1 << 20)).take(4).collect();
    for r in &fresh {
        for (start, size) in r.chunks() {
            assert!(
                start + size <= old.0 || start >= old.0 + old.1,
                "retired range {old:?} handed out again at {start:#x}"
            );
        }
    }
}

struct PanicsOnDrop;
impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("stored destructor unwinds");
    }
}

#[test]
#[cfg_attr(miri, ignore = "re-runs itself in a child process, which Miri's isolation forbids")]
fn retired_range_survives_unwinding_free() {
    if !cfg!(unix)
        || !crate::isolated::in_child("region_unwind_test::retired_range_survives_unwinding_free")
    {
        return;
    }
    // A panicking free callback.
    let region = dedicated_region();
    let old = first_chunk(&region);
    region.on_free(Box::new(|| panic!("free callback unwinds")));
    assert!(catch_unwind(AssertUnwindSafe(move || drop(region))).is_err());
    assert_not_reused(old);

    // A panicking destructor of a value stored in the region.
    let region = dedicated_region();
    let old = first_chunk(&region);
    {
        let _scope = region.enter();
        let _value = P::new(PanicsOnDrop);
    }
    assert!(catch_unwind(AssertUnwindSafe(move || drop(region))).is_err());
    assert_not_reused(old);
}
