// compile-fail: lifetime may not live long enough
// An owned program cannot hand out `&'static Program`; only `leak`, which gives the program up for good, can.
use tsrs_compiler::{OwnedProgram, Program};

pub fn escape(owner: &OwnedProgram) -> &'static Program {
    owner.get()
}
