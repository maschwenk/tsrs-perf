// expect: error E0597
// Shape 2, a handle used after its region is freed: a view borrows the owner.
use arma::kernels::{FileVersion, build_file};
use arma::mem::FileRegion;
fn main() {
    let sizes = common::Sizes::small(1);
    let root;
    {
        let v: FileVersion = FileRegion::build(|cx, b| build_file(cx, b, 1, sizes));
        root = v.view().root;
    }
    println!("{:?}", root.kind());
}
