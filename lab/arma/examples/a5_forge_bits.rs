// expect: error E0423
// Shape 5, a handle forged from bits: `Ptr`'s fields are private and there is no constructor from bits.
use arma::mem::Ptr;
use arma::slice::Type;
fn main() {
    let t: Ptr<'static, Type<'static>> = Ptr(std::num::NonZeroU32::new(8).unwrap(), std::marker::PhantomData);
    println!("{}", t.id);
}
