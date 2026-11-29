// expect: error E0277
// Shape 3 on checker data: `Type` has plain cells, so `P<Type>` is `!Send` (auto traits, no decree).
use armc::slice::{TypeTag, new_type};
fn main() {
    let t = new_type(0, 1, TypeTag::Intrinsic);
    std::thread::scope(|s| {
        s.spawn(move || t.flags.set(1));
    });
}
