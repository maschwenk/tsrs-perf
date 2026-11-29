// expect: compiles (contract)
// The 07:05 ruling's question: can a reference outlive its owner? `P::get` hands out `&'static` for region data, so a
// reference kept past `FileVersion::release` is accepted by the compiler; only the `unsafe` release's contract forbids
// it. Here through the region API directly (the kernel's `release` is private).
use armc::mem::Region;
use armc::slice::{TypeTag, new_type, Type};
fn main() {
    let mut r = Region::new();
    let kept: &'static Type = r.enter(|| new_type(0, 1, TypeTag::Intrinsic)).get();
    // SAFETY: violated on purpose: `kept` outlives the region.
    unsafe { r.free() };
    println!("{}", kept.id);
}
