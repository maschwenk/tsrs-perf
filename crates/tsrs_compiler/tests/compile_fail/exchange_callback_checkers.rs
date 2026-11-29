// compile-fail: E0277
// diagnostic-contains: cannot be known at compilation time
use tsrs_compiler::OwnedProgram;

// An exchange needs a sized pointee. A pool visitor receives the unsized view.
fn requires_movable_record<T: Sized>(_: &mut T) {}

pub fn visit(owner: &OwnedProgram) {
    owner.for_each_checker_parallel(|_, checker| requires_movable_record(checker));
}
