// expect: compiles (contract)
// Shape 2: the free is `unsafe` and its contract says no handle into the region is used again; the type system
// does not know which handles point into it. Safe code alone cannot reach this: dropping a `Region` leaks it.
use armc::mem::Region;
use armc::slice::{TypeTag, new_type};
fn main() {
    let mut r = Region::new();
    let t = r.enter(|| new_type(0, 1, TypeTag::Intrinsic));
    // SAFETY: violated on purpose: `t` is used below.
    unsafe { r.free() };
    let _ = Region::new().enter(|| new_type(0, 2, TypeTag::Intrinsic));
    println!("{}", t.id);
}
