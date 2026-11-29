// expect: error lifetime
// The bug arm C's first K4 had: a program-lifetime checker keeps (in its pools) an object allocated in a per-file
// scratch region.
use arma::mem::Region;
use arma::slice::{Pool, Type, TypeTag, new_type};
fn main() {
    Region::scope(|cx| {
        let pool: Pool<'_, Type<'_>> = Pool::default();
        pool.give(new_type(cx, 0, 0, TypeTag::Intrinsic));
        Region::scope(|scratch| {
            pool.give(new_type(scratch, 0, 1, TypeTag::Intrinsic));
        });
        pool.pop();
    });
}
