// expect: error lifetime
// Shape 4, a scratch value escaping: the scope's result cannot name its brand.
use arma::mem::Region;
use arma::slice::{TypeTag, new_type};
fn main() {
    let t = Region::scope(|cx| new_type(cx, 0, 1, TypeTag::Intrinsic));
    println!("{}", t.id);
}
