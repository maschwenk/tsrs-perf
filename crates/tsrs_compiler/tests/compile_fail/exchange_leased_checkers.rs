// compile-fail: E0277
// diagnostic-contains: cannot be known at compilation time
use tsrs_compiler::{Context, OwnedProgram};

pub fn exchange(first: &OwnedProgram, second: &OwnedProgram, context: &Context) {
    let mut a = first.get_type_checker(context);
    let mut b = second.get_type_checker(context);
    std::mem::swap(&mut *a, &mut *b);
}
