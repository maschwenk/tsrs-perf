// expect: error E0507
// Shape 1, freeing through a reference parameter: in arm A storage is freed only by dropping its owner, and an
// owner cannot be moved out of a reference.
use arma::kernels::FileVersion;
fn free_it(v: &FileVersion) {
    drop(*v);
}
fn main() {
    let _ = free_it;
}
