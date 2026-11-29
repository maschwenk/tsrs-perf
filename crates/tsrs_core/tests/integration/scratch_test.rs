//! `ScratchRegion` and `Cx`: values allocated through a region's context, destructors run when it is reset or
//! dropped, and the region's memory is fresh again after a reset. Small enough for the targeted Miri job.

use std::cell::Cell;
use std::rc::Rc;
use tsrs_core::arena::ScratchRegion;

struct CountsDrop(Rc<Cell<u32>>);

impl Drop for CountsDrop {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn values_live_until_reset_and_drop_once() {
    let drops = Rc::new(Cell::new(0));
    let mut region = ScratchRegion::new(4096);
    {
        let cx = region.cx();
        let a = cx.alloc(41u64);
        let b = cx.alloc(CountsDrop(Rc::clone(&drops)));
        let list = cx.alloc_slice(&[1u32, 2, 3]);
        assert_eq!(*a + 1, 42);
        assert_eq!(list.iter().sum::<u32>(), 6);
        assert_eq!(b.get().0.get(), 0);
    }
    assert_eq!(drops.get(), 0);
    region.reset();
    assert_eq!(drops.get(), 1, "reset runs the region's destructors once");
    let c = region.cx().alloc(CountsDrop(Rc::clone(&drops)));
    assert_eq!(c.get().0.get(), 1);
    drop(region);
    assert_eq!(drops.get(), 2, "dropping the owner frees the region and runs its destructors");
}

#[test]
fn many_values_across_chunks() {
    let mut region = ScratchRegion::new(4096);
    for round in 0..3u64 {
        let cx = region.cx();
        let handles: Vec<_> = (0..2000u64).map(|i| cx.alloc([i, round, i ^ round])).collect();
        for (i, h) in handles.iter().enumerate() {
            assert_eq!(h.get()[0], i as u64);
            assert_eq!(h.get()[1], round);
        }
        region.reset();
    }
    assert!(region.allocated_bytes() > 0);
}
