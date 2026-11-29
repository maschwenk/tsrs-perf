// expect: error lifetime
// The critique's nested misrouting: inside a region, allocating through the outer (immortal) context an object that
// holds a region handle. The target is the context itself, so the brand must match.
use arma::mem::{Cx, Region};
use arma::slice::{TypeTag, new_type};
static mut KEEP: Option<arma::mem::Ptr<'static, Option<arma::slice::T<'static>>>> = None;
fn main() {
    Region::scope(|cx| {
        let t = new_type(cx, 0, 1, TypeTag::Intrinsic);
        let kept = Cx::leaked().alloc(Some(t));
        let _ = std::hint::black_box(kept);
        let _: arma::mem::Ptr<'static, Option<arma::slice::T<'static>>> = kept;
    });
}
