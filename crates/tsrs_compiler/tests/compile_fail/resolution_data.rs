// compile-fail: E0616
use tsrs_compiler::OwnedProgram;

pub fn copy_resolution_cache(owner: &OwnedProgram) -> impl Copy {
    owner.resolution_data
}
