// compile-fail: E0515
use tsrs_compiler::OwnedProgram;

pub fn first_file(owner: OwnedProgram) -> &'static impl Sized {
    &owner.get_source_files()[0]
}
