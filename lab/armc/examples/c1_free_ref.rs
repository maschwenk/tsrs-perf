// expect: error E0507
// Shape 1: a region is freed by value (`unsafe fn free(self)`), which cannot be done through a reference.
use armc::mem::Region;
fn free_it(r: &Region) {
    unsafe { (*r).free() };
}
fn main() {
    let _ = free_it;
}
