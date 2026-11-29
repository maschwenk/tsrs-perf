// compile-fail: E0502
// A scratch region cannot be reset while a value allocated in it is alive.
use tsrs_core::arena::ScratchRegion;

pub fn reset_under_a_value() -> u32 {
    let mut region = ScratchRegion::new(4096);
    let value = region.cx().alloc(7u32);
    region.reset();
    *value
}
