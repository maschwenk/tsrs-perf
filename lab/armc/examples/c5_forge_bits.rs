// expect: error E0423
// Shape 5: `P`'s fields are private and there is no constructor from bits.
use armc::mem::P;
use armc::slice::Type;
fn main() {
    let t: P<Type> = P(std::num::NonZeroU32::new(8).unwrap(), std::marker::PhantomData);
    println!("{}", t.id);
}
