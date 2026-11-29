// compiles
// The control: allocate, use, then reset and allocate again once nothing from the first round is alive.
use tsrs_core::arena::ScratchRegion;

pub fn round_trip() -> u32 {
    let mut region = ScratchRegion::new(4096);
    let first = *region.cx().alloc(7u32);
    region.reset();
    let second = *region.cx().alloc(first + 1);
    second
}
