// compile-fail: E0277
// An allocation context cannot move to another thread (one thread allocates in an arena at a time).
use tsrs_core::arena::ScratchRegion;

pub fn other_thread() {
    let region = ScratchRegion::new(4096);
    let cx = region.cx();
    std::thread::scope(|s| {
        s.spawn(move || cx.alloc(1u32).get() + 1);
    });
}
