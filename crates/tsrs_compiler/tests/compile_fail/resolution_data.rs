// compile-fail: E0616
// diagnostic-contains: resolution_data
use tsrs_compiler::OwnedProgram;

pub fn copy_resolution_cache(owner: &OwnedProgram) -> impl Copy {
    owner.resolution_data
}
