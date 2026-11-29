// compile-fail: E0597
// A value allocated in a scratch region cannot be used after the region is gone.
use tsrs_core::arena::ScratchRegion;

pub fn escape() -> u32 {
    let kept;
    {
        let region = ScratchRegion::new(4096);
        kept = region.cx().alloc(7u32);
    }
    *kept
}
