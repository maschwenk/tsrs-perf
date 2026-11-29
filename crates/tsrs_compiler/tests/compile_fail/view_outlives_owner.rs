// compile-fail: E0505
// A program borrowed from its owner cannot be used after the owner is dropped (the drop frees the program).
use tsrs_compiler::{OwnedProgram, Program};

pub fn keep(owner: OwnedProgram) -> usize {
    let program: &Program = owner.get();
    drop(owner);
    program.get_source_files().len()
}
