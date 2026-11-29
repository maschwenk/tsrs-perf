// compile-fail: E0515
// An owned program cannot hand out `&'static Program`; only `leak`, which gives the program up for good, can.
use tsrs_compiler::{OwnedProgram, Program};

pub fn escape(owner: &OwnedProgram) -> &'static Program {
    owner.get()
}

pub fn escape_owned(owner: OwnedProgram) -> &'static Program {
    &owner
}
