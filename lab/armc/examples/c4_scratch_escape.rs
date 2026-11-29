// expect: compiles (contract)
// Shape 4: `with_scratch` is `unsafe`; its contract says nothing allocated inside escapes.
use armc::mem::with_scratch;
use armc::slice::{TypeTag, new_type};
fn main() {
    // SAFETY: violated on purpose.
    let t = unsafe { with_scratch(|| new_type(0, 1, TypeTag::Intrinsic)) };
    println!("{}", t.id);
}
