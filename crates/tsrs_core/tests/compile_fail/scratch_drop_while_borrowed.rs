// compile-fail: E0505
// A scratch region cannot be dropped (freed) while a value allocated in it is alive.
use tsrs_core::arena::ScratchRegion;

pub fn free_under_a_value() -> u32 {
    let region = ScratchRegion::new(4096);
    let value = region.cx().alloc(7u32);
    drop(region);
    *value
}
